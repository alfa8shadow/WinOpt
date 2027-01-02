//! Scoped automatic AC processor preference. The CLI owns the writer lock,
//! snapshot, compare-before-write, verification and rollback, including on EOF.
use super::*;
use egui::{RichText, Ui};
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, BufRead, BufReader},
    path::PathBuf,
    process::{ChildStdin, Stdio},
    sync::mpsc::{self, Receiver, Sender},
};
mod presets;
use presets::{Boost, Mode, Plan};

fn rule() -> io::Result<PathBuf> {
    Ok(Preferences::path()?.with_file_name("game-rule.json"))
}
pub(super) fn journal() -> io::Result<PathBuf> {
    Ok(Preferences::path()?.with_file_name("automatic.db"))
}
fn rule_value(old: u8, plan: Plan) -> Value {
    if let Some(other) = plan.original_ac1 {
        let (base, second) = plan.targets();
        let mut v = json!({"rule":"profile-balanced-ac-v6","mode":plan.mode.key(),"original":old,"original_ac1":other,"target":base,"target_ac1":second,"slider":plan.target});
        if let Boost::Reviewed(previous) = plan.boost {
            v["boost_original"] = json!(previous);
            v["boost_target"] = json!(plan.mode.boost());
        }
        return v;
    }
    if let Boost::Reviewed(previous) = plan.boost {
        return json!({"rule":"profile-balanced-ac-v4","mode":plan.mode.key(),"original":old,"target":plan.target,"boost_original":previous,"boost_target":plan.mode.boost()});
    }
    json!({"rule":"profile-balanced-ac-v3","mode":plan.mode.key(),"original":old,"target":plan.target})
}
fn read_rule(data: &[u8]) -> Option<(u8, Plan)> {
    let mut v: Value = serde_json::from_slice(data).ok()?;
    // Only Work retains the exact same two-class policy across versions.
    if v["rule"] == "profile-balanced-ac-v5"
        && v["mode"] == Mode::Work.key()
        && v.get("slider").is_none()
    {
        v["rule"] = json!("profile-balanced-ac-v6");
        v["slider"] = v["target"].clone();
    }
    let old = u8::try_from(v["original"].as_u64()?).ok()?;
    let hybrid = v["rule"] == "profile-balanced-ac-v6";
    let target = u8::try_from(v[if hybrid { "slider" } else { "target" }].as_u64()?).ok()?;
    let legacy = v == json!({"rule":"games-balanced-ac-v1","original":old,"target":15})
        || v == json!({"rule":"games-balanced-ac-v2","original":old,"target":target});
    let mode = if legacy {
        Mode::Games
    } else {
        Mode::ALL.into_iter().find(|mode| v["mode"] == mode.key())?
    };
    let original_ac1 = if hybrid {
        Some(u8::try_from(v["original_ac1"].as_u64()?).ok()?)
    } else {
        None
    };
    let boost =
        if v["rule"] == "profile-balanced-ac-v4" || (hybrid && v.get("boost_original").is_some()) {
            Boost::Reviewed(u8::try_from(v["boost_original"].as_u64()?).ok()?)
        } else {
            Boost::Keep
        };
    let plan = Plan {
        original_ac1,
        boost,
        target,
        ..mode.preset()
    };
    (plan.valid() && old <= 100 && plan.improves(old) && (legacy || v == rule_value(old, plan)))
        .then_some((old, plan))
}
fn save_rule(rule_data: Option<(u8, Plan)>) -> io::Result<()> {
    let path = rule()?;
    if let Some((old, plan)) = rule_data {
        let data = serde_json::to_vec(&rule_value(old, plan))?;
        if !plan.remember || read_rule(&data) != Some((old, plan)) {
            return Err(io::Error::other("invalid profile"));
        }
        preferences::write_file(&path, &data)
    } else {
        match fs::remove_file(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            r => r,
        }
    }
}

// Only game clients. Library folders also contain launchers, installers and crash reporters.
pub(super) fn game_name(exe: &str) -> Option<&'static str> {
    let path = exe.replace('/', "\\").to_lowercase();
    let (_, name) = path.rsplit_once('\\')?;
    Some(match name {
        "cs2.exe" if path.ends_with(r"\game\bin\win64\cs2.exe") => "Counter-Strike 2",
        "dota2.exe" if path.ends_with(r"\game\bin\win64\dota2.exe") => "Dota 2",
        "fortniteclient-win64-shipping.exe" => "Fortnite",
        "valorant-win64-shipping.exe" => "VALORANT",
        "league of legends.exe" => "League of Legends",
        "r5apex.exe" | "r5apex_dx12.exe" => "Apex Legends",
        "gta5.exe" | "gta5_enhanced.exe" => "Grand Theft Auto V",
        "rdr2.exe" => "Red Dead Redemption 2",
        "cyberpunk2077.exe" => "Cyberpunk 2077",
        "witcher3.exe" => "The Witcher 3",
        "eldenring.exe" => "Elden Ring",
        "tslgame.exe" => "PUBG",
        "rocketleague.exe" => "Rocket League",
        "crossout.exe" => "Crossout",
        "overwatch.exe" => "Overwatch",
        "robloxplayerbeta.exe" => "Roblox",
        "warframe.x64.exe" => "Warframe",
        "forzahorizon5.exe" => "Forza Horizon 5",
        "baldursgate3.exe" | "bg3.exe" | "bg3_dx11.exe" => "Baldur’s Gate 3",
        "rustclient.exe" => "Rust",
        "eurotrucks2.exe" => "Euro Truck Simulator 2",
        "worldoftanks.exe" => "World of Tanks",
        "minecraft.windows.exe" => "Minecraft",
        "genshinimpact.exe" => "Genshin Impact",
        "aces.exe" if path.contains(r"\war thunder\") => "War Thunder",
        _ => return None,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    Idle,
    Checking,
    Review(u8),
    Waiting,
    Starting,
    Active(Option<&'static str>, u8),
    Stopping,
    Restored,
    WatchingAgain,
    Battery,
    OtherPlan,
    BoostUnavailable,
    ClassUnavailable,
    ClassChanged,
    Already,
    Changed,
    Unavailable,
    Interrupted,
    SaveError,
    Pending,
}
enum Event {
    State(Status),
    Reviewed(Plan),
    Live(ChildStdin, Option<&'static str>, u8),
}
struct Job {
    events: Receiver<Event>,
    control: Option<Sender<()>>,
    pipe: Option<ChildStdin>,
    automatic: bool,
}
pub(super) struct Pilot {
    draft: Plan,
    current: Plan,
    job: Option<Job>,
    status: Status,
    saved: bool,
}
impl Default for Pilot {
    fn default() -> Self {
        Self {
            draft: Mode::Games.recommended(),
            current: Plan::default(),
            job: None,
            status: Status::Idle,
            saved: false,
        }
    }
}
struct Worker {
    plan: Plan,
    tx: Sender<Event>,
    rx: Receiver<()>,
    ctx: egui::Context,
}
impl Worker {
    fn send(&self, event: Event) -> io::Result<()> {
        self.tx
            .send(event)
            .map_err(|_| io::Error::other("window closed"))?;
        self.ctx.request_repaint();
        Ok(())
    }
    fn state(&self, s: Status) -> io::Result<()> {
        self.send(Event::State(s))
    }
    fn cancelled(&self) -> bool {
        matches!(self.rx.try_recv(), Err(mpsc::TryRecvError::Disconnected))
    }
}

fn eligibility(mut plan: Plan, v: &Value, reviewed: bool) -> Result<(u8, Plan), Status> {
    if v["preview"] != true
        || v["measured"] != false
        || v.get("seconds") != Some(&json!(plan.seconds()))
        || v.get("until_exit") != Some(&Value::Null)
    {
        return Err(Status::Unavailable);
    }
    if v["balanced_active"] != true {
        return Err(Status::OtherPlan);
    }
    if v["ac_power"] != true {
        return Err(Status::Battery);
    }
    let other = match v["class1_required"].as_bool() {
        Some(true) => Some(
            v["current_ac1"]
                .as_u64()
                .filter(|n| *n <= 100)
                .ok_or(Status::ClassUnavailable)? as u8,
        ),
        Some(false)
            if v.get("current_ac1") == Some(&Value::Null)
                && v.get("proposed_ac1") == Some(&Value::Null) =>
        {
            None
        }
        _ => return Err(Status::ClassUnavailable),
    };
    if reviewed && plan.original_ac1 != other {
        return Err(if plan.original_ac1.is_some() != other.is_some() {
            Status::ClassChanged
        } else {
            Status::Changed
        });
    }
    plan.original_ac1 = other;
    let (base, second) = plan.targets();
    if v["proposed_ac1"] != json!(second) {
        return Err(Status::ClassUnavailable);
    }
    if v["proposed_ac"] != base {
        return Err(Status::Unavailable);
    }
    match v["original_ac"].as_u64() {
        Some(n) if n <= 100 && !plan.improves(n as u8) => Err(Status::Already),
        Some(n) if n <= 100 => Ok((n as u8, plan)),
        _ => Err(Status::Unavailable),
    }
}
fn inspect(plan: Plan, reviewed: bool) -> Result<(u8, Plan), Status> {
    if let Boost::Reviewed(expected) = plan.boost
        && winopt_power::boost::read().ok() != Some(expected)
    {
        return Err(Status::Changed);
    }
    let path = journal().map_err(|_| Status::Unavailable)?;
    if path.try_exists().map_err(|_| Status::Unavailable)? {
        let db = Storage::open_read_only(&path).map_err(|_| Status::Unavailable)?;
        if !detect_pending(&db)
            .map_err(|_| Status::Unavailable)?
            .pending_transactions
            .is_empty()
        {
            return Err(Status::Pending);
        }
    }
    let out = sweep::runner()
        .and_then(|mut cmd| {
            cmd.args(["--cpu-epp-trial", &plan.target.to_string()]);
            if let Some(cap) = plan.p_cap() {
                cmd.arg("--hybrid-p-cap").arg(cap.to_string());
            }
            if let Some(seconds) = plan.seconds() {
                cmd.arg("--seconds").arg(seconds.to_string());
            } else {
                cmd.args(["--until-stopped", "--cancel-on-eof"]);
            }
            cmd.output()
        })
        .map_err(|_| Status::Unavailable)?;
    if !out.status.success() {
        return Err(Status::Unavailable);
    }
    eligibility(
        plan,
        &serde_json::from_slice(&out.stdout).map_err(|_| Status::Unavailable)?,
        reviewed,
    )
}
fn receipt(plan: Plan, v: &Value, game: Option<&ProcessRow>) -> bool {
    if plan.automatic() != game.is_some() {
        return false;
    }
    let identity = game.map_or(Value::Null, |p| json!([p.pid, p.started, p.name]));
    let seconds = json!(plan.seconds());
    v["trial"].as_str().is_some_and(|s| !s.is_empty())
        && v["applied_boost"] == json!(plan.transition().map(|(_, n)| n))
        && v["applied_ac"] == plan.targets().0
        && v["applied_ac1"] == json!(plan.targets().1)
        && v["measured"] == false
        && v.get("seconds") == Some(&seconds)
        && v.get("until_exit") == Some(&identity)
}
fn restored(first: &Value, last: &Value, old: u8, plan: Plan) -> bool {
    last["trial"] == first["trial"]
        && last["restored_ac_epp"] == old
        && last["reason"].is_string()
        && last["restored_ac_epp1"] == json!(plan.original_ac1)
        && last["restored_boost"] == json!(plan.transition().map(|(n, _)| n))
}
#[derive(Debug, PartialEq, Eq)]
enum End {
    Done,
    PowerChanged,
}
fn session_end(plan: Plan, last: &Value) -> io::Result<End> {
    match last["reason"].as_str() {
        Some("power_changed") if plan.minutes == 0 => Ok(End::PowerChanged),
        Some("process_lost") if plan.automatic() => Ok(End::Done),
        Some("completed") if plan.minutes > 0 => Ok(End::Done),
        Some("cancelled" | "power_changed" | "output_closed") => Ok(End::Done),
        _ => Err(io::Error::other("unexpected profile termination")),
    }
}
impl Worker {
    fn apply(&self, old: u8, game: Option<(&ProcessRow, &'static str)>) -> io::Result<End> {
        let db = journal()?;
        if let Some(dir) = db.parent() {
            fs::create_dir_all(dir)?;
        }
        let mut cmd = sweep::runner()?;
        cmd.args([
            "--cpu-epp-trial",
            &self.plan.target.to_string(),
            "--expected-ac",
            &old.to_string(),
            "--approved",
            "--cancel-on-eof",
            "--database",
        ])
        .arg(db);
        if let Some(cap) = self.plan.p_cap() {
            cmd.arg("--hybrid-p-cap").arg(cap.to_string());
        }
        if let Some(other) = self.plan.original_ac1 {
            cmd.arg("--expected-ac1").arg(other.to_string());
        }
        if let Some((before, after)) = self.plan.transition() {
            cmd.arg("--ac-boost")
                .arg(before.to_string())
                .arg(after.to_string());
        }
        if let Some((p, _)) = game {
            cmd.args([
                "--until-exit",
                &p.pid.to_string(),
                &p.started.to_string(),
                &p.name,
            ]);
        }
        if let Some(seconds) = self.plan.seconds() {
            cmd.arg("--seconds").arg(seconds.to_string());
        } else {
            cmd.arg(if game.is_some() {
                "--while-playing"
            } else {
                "--until-stopped"
            });
        }
        self.state(Status::Starting)?;
        if self.cancelled() {
            return Ok(End::Done);
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut pipe = child.stdin.take();
        let result = (|| {
            let invalid = || io::Error::other("invalid change receipt");
            let mut lines = BufReader::new(child.stdout.take().ok_or_else(invalid)?).lines();
            let first: Value = serde_json::from_str(&lines.next().ok_or_else(invalid)??)?;
            if !receipt(self.plan, &first, game.map(|(p, _)| p)) {
                return Err(invalid());
            }
            self.send(Event::Live(
                pipe.take().ok_or_else(invalid)?,
                game.map(|(_, title)| title),
                old,
            ))?;
            let last: Value = serde_json::from_str(&lines.next().ok_or_else(invalid)??)?;
            if !restored(&first, &last, old, self.plan) || lines.next().is_some() {
                return Err(invalid());
            }
            session_end(self.plan, &last)
        })();
        drop(pipe);
        let status = child.wait()?;
        if !status.success() {
            return Err(io::Error::other("unverified restore"));
        }
        result
    }
    fn run(&mut self, automatic: bool, resume: Option<u8>) -> Result<Status, Status> {
        let old = if let Some(value) = resume {
            value
        } else {
            if self.plan.boost == Boost::Profile {
                self.plan.boost = Boost::Reviewed(
                    winopt_power::boost::read().map_err(|_| Status::BoostUnavailable)?,
                );
            }
            let (value, reviewed) = inspect(self.plan, false)?;
            self.plan = reviewed;
            self.send(Event::Reviewed(self.plan))
                .map_err(|_| Status::Unavailable)?;
            self.state(Status::Review(value))
                .map_err(|_| Status::Unavailable)?;
            if self.rx.recv().is_err() {
                return Ok(Status::Idle);
            }
            value
        };
        if !automatic {
            let mut check = resume.is_some();
            loop {
                if self.cancelled() {
                    return Ok(Status::Idle);
                }
                if check {
                    if winopt_diag::detect_ac_power_status() != Some(true) {
                        self.state(Status::Battery)
                            .map_err(|_| Status::Unavailable)?;
                        while winopt_diag::detect_ac_power_status() != Some(true) {
                            if !matches!(
                                self.rx.recv_timeout(Duration::from_secs(8)),
                                Err(mpsc::RecvTimeoutError::Timeout)
                            ) {
                                return Ok(Status::Idle);
                            }
                        }
                    }
                    match inspect(self.plan, true) {
                        Ok((v, _)) if v == old => {}
                        Ok(_) | Err(Status::Already) => return Err(Status::Changed),
                        Err(e) => return Err(e),
                    }
                }
                match self.apply(old, None).map_err(|_| Status::Interrupted)? {
                    End::Done => return Ok(Status::Restored),
                    End::PowerChanged => check = true,
                }
            }
        }
        let mut system = System::new().map_err(|_| Status::Unavailable)?;
        let mut previous = None;
        let mut last = None;
        loop {
            if self.cancelled() {
                return Ok(Status::Idle);
            }
            system.refresh_processes_specifics(
                ProcessesToUpdate::All,
                true,
                sysinfo::ProcessRefreshKind::nothing()
                    .with_exe(sysinfo::UpdateKind::OnlyIfNotSet)
                    .without_tasks(),
            );
            let active = system
                .processes()
                .values()
                .filter_map(|p| {
                    let path = p.exe()?.to_str()?;
                    let title = game_name(path)?;
                    let started = p.start_time();
                    if started == 0 || p.pid().as_u32() == 0 {
                        return None;
                    }
                    Some((
                        ProcessRow {
                            pid: p.pid().as_u32(),
                            started,
                            name: p.name().to_string_lossy().into_owned(),
                            executable: path.into(),
                        },
                        title,
                    ))
                })
                .max_by_key(|(p, _)| p.started);
            let mut state = if previous.is_some() {
                Status::WatchingAgain
            } else {
                Status::Waiting
            };
            if let Some((game, title)) = active {
                let id = (game.pid, game.started);
                if winopt_diag::detect_ac_power_status() != Some(true) {
                    state = Status::Battery;
                } else if previous != Some(id) {
                    match inspect(self.plan, true) {
                        Ok((v, _)) if v == old => {
                            if self.cancelled() {
                                return Ok(Status::Idle);
                            }
                            let end = self
                                .apply(old, Some((&game, title)))
                                .map_err(|_| Status::Interrupted)?;
                            if self.plan.minutes > 0 {
                                return Ok(Status::Restored);
                            }
                            previous = (end == End::Done).then_some(id);
                            last = None;
                            state = Status::WatchingAgain;
                        }
                        Ok(_) | Err(Status::Already) => return Err(Status::Changed),
                        Err(Status::Battery) => state = Status::Battery,
                        Err(Status::OtherPlan) => state = Status::OtherPlan,
                        Err(e) => return Err(e),
                    }
                }
            }
            if last != Some(state) {
                self.state(state).map_err(|_| Status::Unavailable)?;
                last = Some(state);
            }
            if !matches!(
                self.rx.recv_timeout(Duration::from_secs(8)),
                Err(mpsc::RecvTimeoutError::Timeout)
            ) {
                return Ok(Status::Idle);
            }
        }
    }
}

impl Pilot {
    pub(super) fn saved(&self) -> bool {
        self.saved
    }
    pub(super) fn running(&self) -> bool {
        self.job.is_some()
    }
    pub(super) fn resume(ctx: &egui::Context) -> Self {
        let mut pilot = Self::default();
        if let Ok(path) = rule()
            && let Ok(data) = fs::read(path)
        {
            pilot.saved = true;
            if let Some((v, plan)) = read_rule(&data) {
                pilot.draft = plan;
                pilot.launch(ctx, plan, Some(v));
            } else {
                pilot.status = Status::Changed;
            }
        }
        pilot
    }
    fn launch(&mut self, ctx: &egui::Context, plan: Plan, resume: Option<u8>) {
        if self.running() || !plan.valid() || (self.saved && resume.is_none()) {
            return;
        }
        let (tx, events) = mpsc::channel();
        let (control, rx) = mpsc::channel();
        let automatic = plan.automatic();
        self.current = plan;
        self.draft = plan;
        let mut worker = Worker {
            plan,
            tx,
            rx,
            ctx: ctx.clone(),
        };
        self.status = Status::Checking;
        let wake = ctx.clone();
        if thread::Builder::new()
            .name("winopt-game-watch".into())
            .spawn(move || {
                let result = worker.run(automatic, resume).unwrap_or_else(|e| e);
                let _ = worker.state(result);
                drop(worker);
                wake.request_repaint();
            })
            .is_err()
        {
            self.status = Status::Unavailable;
            return;
        }
        self.job = Some(Job {
            events,
            control: Some(control),
            pipe: None,
            automatic,
        });
    }
    fn stop(&mut self) {
        if let Some(job) = &mut self.job {
            job.control.take();
            job.pipe.take();
            self.status = Status::Stopping;
        } else {
            self.status = Status::Idle;
        }
        if self.saved {
            if save_rule(None).is_err() {
                self.status = Status::SaveError;
            } else {
                self.saved = false;
            }
        }
    }
    pub(super) fn poll(&mut self) {
        if let Some(job) = &mut self.job {
            loop {
                match job.events.try_recv() {
                    Ok(Event::Reviewed(plan)) => self.current = plan,
                    Ok(Event::State(s)) => {
                        if s != Status::Starting {
                            job.pipe.take();
                        }
                        if self.status != Status::SaveError
                            && (job.control.is_some()
                                || matches!(
                                    s,
                                    Status::Interrupted | Status::Restored | Status::Idle
                                ))
                        {
                            self.status = s;
                        }
                    }
                    Ok(Event::Live(pipe, title, old)) => {
                        if job.control.is_some() {
                            job.pipe = Some(pipe);
                            self.status = Status::Active(title, old);
                        }
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        self.job = None;
                        if matches!(
                            self.status,
                            Status::Starting
                                | Status::Active(..)
                                | Status::Stopping
                                | Status::Checking
                                | Status::Review(_)
                        ) {
                            self.status = Status::Interrupted;
                        }
                        break;
                    }
                }
            }
        }
    }
}
impl WinOptApp {
    pub(super) fn automatic_active(&self) -> bool {
        self.auto.running() || self.pilot.running()
    }
    fn pilot_message(&self) -> String {
        use Status::*;
        let (r, e) = match self.pilot.status {
            Idle => (
                "Проверка питания и настройка процессора без таймера.",
                "Check power and adjust CPU settings without a timer.",
            ),
            Checking => (
                "Проверяем питание и настройки Windows…",
                "Checking power and Windows settings…",
            ),
            Review(_) => (
                "Проверка завершена. Подтвердите изменения.",
                "Review the proposed change.",
            ),
            Waiting => (
                "Автоматический режим включён. Ожидаем запуск игры.",
                "Automatic mode is waiting for a game.",
            ),
            Starting => (
                "Применяем и проверяем настройки…",
                "Applying and checking settings…",
            ),
            Active(title, _) => {
                return format!(
                    "{} · {}",
                    title.map(str::to_owned).unwrap_or_else(|| self
                        .pilot
                        .current
                        .title(self.localizer.language() == Language::Russian)
                        .to_owned()),
                    self.tr(
                        "Режим производительности включён",
                        "Performance mode is active"
                    )
                );
            }
            Stopping => (
                "Останавливаем режим и проверяем возврат настроек…",
                "Stopping and checking restoration…",
            ),
            Restored => (
                "Готово. Исходные настройки процессора восстановлены.",
                "Done. Original CPU settings restored.",
            ),
            WatchingAgain => (
                "Настройки восстановлены. Ожидаем следующую игру.",
                "Settings restored. Waiting for the next game.",
            ),
            Battery => (
                "Подключите компьютер к сети. Настройки не изменены.",
                "Connect AC power. Settings unchanged.",
            ),
            BoostUnavailable => (
                "Режим Boost недоступен. Снимите отметку турборежима и повторите.",
                "Boost unavailable. Clear the CPU boost checkbox and retry.",
            ),
            ClassUnavailable => (
                "Не удалось проверить EPP для всех классов ядер. Профиль не применён.",
                "Could not verify EPP for all core classes. Profile not applied.",
            ),
            ClassChanged => (
                "Для этих классов ядер нужно новое подтверждение. Выключите профиль и включите его снова.",
                "Core classes require new approval. Turn the profile off and back on.",
            ),
            OtherPlan => (
                "Нужна схема «Сбалансированная». Текущая схема сохранена.",
                "Balanced plan required. Current plan unchanged.",
            ),
            Already => (
                "Текущая настройка уже соответствует цели профиля.",
                "Current setting already meets the profile goal.",
            ),
            Changed => (
                "Настройки изменились. Выключите профиль и включите его снова.",
                "Settings changed. Turn the profile off and back on.",
            ),
            Unavailable => (
                "Не удалось проверить параметры питания. Проверьте доступ к схеме питания и журналу восстановления.",
                "Power check failed. Check access to power settings and the recovery journal.",
            ),
            Interrupted => (
                "Возврат настроек не подтверждён. Проверьте восстановление.",
                "Restoration unconfirmed. Check Recovery.",
            ),
            SaveError => (
                "Не удалось сохранить выбор. Проверьте доступ к папке WinOpt.",
                "Could not save your choice. Check access to the WinOpt folder.",
            ),
            Pending => (
                "Остались незавершённые изменения. Откройте восстановление.",
                "Unfinished changes. Open Recovery.",
            ),
        };
        self.tr(r, e).into()
    }
    pub(super) fn pilot_bar(&mut self, ui: &mut Ui) {
        let p = design::colors(ui);
        design::wash(ui, p.accent);
        ui.spacing_mut().item_spacing = egui::vec2(16., 6.);
        let ru = self.localizer.language() == Language::Russian;
        let tr = |r, e| if ru { r } else { e };
        let enabled = self.pilot.current.automatic()
            && (self.pilot.saved
                || (self.pilot.running()
                    && !matches!(self.pilot.status, Status::Checking | Status::Review(_))));
        let busy = self.pilot.running() || self.pilot.saved;
        let auto = self.pilot.job.as_ref().is_some_and(|j| j.automatic);
        let available = !self.capture_running
            && !self.busy()
            && !self.auto.running()
            && self.pending.is_none()
            && self.confirm.is_none();
        let message = if self.capture_running {
            tr("Сначала завершите запись игры.", "Finish recording first.").into()
        } else {
            self.pilot_message()
        };
        let warn = matches!(
            self.pilot.status,
            Status::Interrupted
                | Status::Pending
                | Status::SaveError
                | Status::Unavailable
                | Status::ClassUnavailable
                | Status::ClassChanged
                | Status::Changed
        );
        let color = if warn {
            ui.visuals().warn_fg_color
        } else if matches!(
            self.pilot.status,
            Status::Active(..) | Status::Restored | Status::WatchingAgain
        ) {
            p.good
        } else {
            p.muted
        };
        let help = tr(
            "WinOpt распознаёт поддерживаемые игры, включая CS2, Dota 2, Fortnite и Crossout. Для других игр выберите программу в оптимизаторе.",
            "WinOpt recognizes supported games including CS2, Dota 2, Fortnite and Crossout. Select other apps in Optimizer.",
        );
        let inline = ui.available_width() > 920. && !warn;
        ui.horizontal_wrapped(|ui| {
            let stop = busy && !auto;
            let label = if stop {
                tr("Остановить", "Stop")
            } else {
                tr("Оптимизировать компьютер", "Optimize computer")
            };
            if !enabled
                && !auto
                && ui
                    .add_enabled(
                        available && self.pilot.status != Status::Stopping,
                        egui::Button::new(
                            RichText::new(label).font(design::bold(15.)).color(p.canvas),
                        )
                        .fill(p.accent)
                        .min_size(egui::vec2(246., 39.)),
                    )
                    .clicked()
            {
                if stop {
                    self.pilot.stop();
                } else {
                    self.pilot.launch(
                        ui.ctx(),
                        Plan {
                            target: 15,
                            remember: false,
                            ..Mode::Boost.preset()
                        },
                        None,
                    );
                }
            }
            if inline {
                let w = (ui.available_size_before_wrap().x - 239.).max(250.);
                ui.allocate_ui_with_layout(
                    egui::vec2(w, 39.),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.add(egui::Label::new(RichText::new(&message).color(color)).wrap())
                            .on_hover_text(help);
                    },
                );
            }
            let mut value = enabled;
            ui.add_enabled_ui(
                available && (!busy || enabled) && self.pilot.status != Status::Stopping,
                |ui| {
                    if design::switch(
                        ui,
                        &mut value,
                        tr("Автоматически в играх", "Automatic game mode"),
                    )
                    .on_hover_text(help)
                    .changed()
                    {
                        if enabled {
                            self.pilot.stop();
                        } else {
                            self.pilot.launch(ui.ctx(), Mode::Games.preset(), None);
                        }
                    }
                },
            );
            if matches!(self.pilot.status, Status::Pending | Status::Interrupted)
                && !busy
                && ui.button(tr("Восстановление", "Recovery")).clicked()
            {
                self.open_pilot_recovery();
            }
        });
        if !inline {
            ui.colored_label(color, message)
                .on_hover_text(match self.pilot.status {
                    Status::Active(_, old) => {
                        let plan = self.pilot.current;
                        if let Some(other) = plan.original_ac1 {
                            format!(
                                "EPP 0 · {old} → {}\nEPP 1 · {other} → {}",
                                plan.targets().0,
                                plan.targets().1.unwrap_or(plan.target)
                            )
                        } else {
                            format!("CPU EPP · {old} → {}", plan.target)
                        }
                    }
                    _ => help.into(),
                });
        }
    }
    fn open_pilot_recovery(&mut self) {
        if let Ok(path) = journal() {
            self.restore_database_path = path.display().to_string();
            self.restore_report = None;
            self.restore_error = None;
        }
        self.selected_section = Section::RestoreCenter;
    }

    pub(super) fn pilot_confirm(&mut self, ctx: &egui::Context) {
        let Status::Review(old) = self.pilot.status else {
            return;
        };
        let Some(job) = self.pilot.job.as_ref() else {
            return;
        };
        let auto = job.automatic;
        let plan = self.pilot.current;
        let ru = self.localizer.language() == Language::Russian;
        let tr = |r, e| if ru { r } else { e };
        let mut accept = false;
        let mut cancel = false;
        let dialog = egui::Modal::new(egui::Id::new("performance-review")).show(ctx, |ui| {
            egui::Frame::new().inner_margin(12).show(ui, |ui| {
                ui.set_width((ctx.screen_rect().width()-90.).clamp(200.,480.));
                ui.spacing_mut().item_spacing.y=12.;
                let duration=plan.duration(ru);
                ui.label(RichText::new(format!("{} · {duration}",plan.title(ru))).font(design::bold(20.)));
                egui::ScrollArea::vertical().max_height((ctx.screen_rect().height()-190.).max(80.)).show(ui, |ui| {
                    ui.label(if plan.mode==Mode::Save{tr("При питании от сети процессор будет экономить энергию во всех программах. Задачи могут выполняться медленнее.","On AC power the CPU will favor energy savings for all apps. Tasks may take longer.")}else{tr("При питании от сети Windows будет отдавать приоритет скорости процессора для всех программ.","On AC power, Windows will favor CPU performance for all apps.")});
                    ui.horizontal_wrapped(|ui| {
                        let label = if plan.original_ac1.is_some() { tr("EPP · класс 0", "EPP · class 0") } else { tr("Энергосбережение процессора (EPP)","CPU energy preference (EPP)") };
                        design::muted(ui,format!("{label} · {old} → {}",plan.targets().0));
                        presets::explain(ui,tr("Чем меньше число, тем важнее скорость и тем меньше Windows экономит энергию. Это не процент загрузки.","Lower values favor speed over energy savings. This is not CPU usage."));
                    });
                    if let Some(other) = plan.original_ac1 {
                        design::muted(ui,format!("{} · {other} → {}",tr("EPP · класс 1","EPP · class 1"),plan.targets().1.unwrap_or(plan.target)));
                        ui.label(tr("На гибридных Intel это E-ядра и P-ядра соответственно. Исходные значения вернутся отдельно для каждого класса.","On hybrid Intel CPUs these are E-cores and P-cores respectively. Each class gets its own original value back."));
                    }
                    if let Boost::Reviewed(n)=plan.boost {
                        let target=plan.mode.boost();
                        if n==target {ui.label(tr("Турборежим уже настроен. Меняется только EPP.","Boost already matches. Only EPP will change."));}
                        else {ui.label(format!("{} · Boost {n} → {target}",plan.mode.boost_label(ru)));}
                    }
                    if auto {
                        ui.label(tr("WinOpt ищет игры раз в 8 секунд. При выходе из игры исходные настройки вернутся.","WinOpt checks for games every 8 seconds and restores the original settings on game exit."));
                    }
                    if plan.remember {
                        ui.label(tr("При каждом запуске WinOpt профиль возобновится после проверки исходной настройки.","WinOpt will resume the profile after checking your original setting at each launch."));
                    }
                    ui.label(tr("При отключении профиля, переходе на батарею или выходе из WinOpt вернём исходные настройки.","Turning off the profile, switching to battery or quitting WinOpt restores the original settings."));
                    if plan.mode!=Mode::Save {
                        ui.colored_label(ui.visuals().warn_fg_color,tr("Возможны нагрев и шум вентиляторов. Прирост FPS не гарантирован.","Heat and fan noise may increase. FPS gains are not guaranteed."));
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    let p=design::colors(ui);
                    accept=ui.add(egui::Button::new(RichText::new(tr("Включить","Enable")).color(p.canvas).strong()).fill(p.accent)).clicked();
                    cancel=ui.button(tr("Отмена","Cancel")).clicked();
                });
            });
        });
        if cancel || dialog.should_close() {
            self.pilot.stop();
        } else if accept {
            if plan.remember && save_rule(Some((old, plan))).is_err() {
                self.pilot.stop();
                self.pilot.status = Status::SaveError;
                return;
            }
            self.pilot.saved = plan.remember;
            self.restore_report = None;
            if let Ok(path) = journal() {
                self.restore_database_path = path.display().to_string();
            }
            self.pilot.status = if auto {
                Status::Waiting
            } else {
                Status::Starting
            };
            if job.control.as_ref().is_none_or(|tx| tx.send(()).is_err()) {
                self.pilot.status = Status::Unavailable;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cancelling_review_disconnects_worker_without_approval() {
        let (control, rx) = mpsc::channel();
        let (tx, events) = mpsc::channel();
        let mut pilot = Pilot {
            job: Some(Job {
                events,
                control: Some(control),
                pipe: None,
                automatic: true,
            }),
            status: Status::Review(33),
            saved: false,
            ..Default::default()
        };
        pilot.stop();
        assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Disconnected));
        tx.send(Event::State(Status::Idle)).unwrap();
        drop(tx);
        pilot.poll();
        assert!(!pilot.running());
        assert_eq!(pilot.status, Status::Idle);
    }
    #[test]
    fn detect_clients_not_launchers() {
        assert_eq!(
            game_name("C:/Steam/game/bin/win64/CS2.exe"),
            Some("Counter-Strike 2")
        );
        for path in [
            "C:/Steam/steamapps/common/Test/launcher.exe",
            "C:/other/cs2.exe",
            "C:/Epic/FortniteLauncher.exe",
            "C:/game/CrashReportClient.exe",
            "C:/test/EasyAntiCheat.exe",
        ] {
            assert_eq!(game_name(path), None);
        }
    }
    #[test]
    fn profile_approval_binds_both_values() {
        for mode in Mode::ALL {
            let plan = Plan {
                boost: Boost::Reviewed(3),
                ..mode.recommended()
            };
            let mut data = rule_value(50, plan);
            assert_eq!(read_rule(data.to_string().as_bytes()), Some((50, plan)));
            assert_eq!(
                read_rule(rule_value(plan.target, plan).to_string().as_bytes()),
                Some((plan.target, plan))
            );
            data["boost_target"] = json!(7);
            assert!(read_rule(data.to_string().as_bytes()).is_none());
            data["boost_target"] = json!(mode.boost());
            data["boost_original"] = json!(7);
            assert!(read_rule(data.to_string().as_bytes()).is_none());
            let legacy = rule_value(50, mode.preset());
            assert_eq!(
                read_rule(legacy.to_string().as_bytes()).unwrap().1.boost,
                Boost::Keep
            );
        }
        let plan = Plan {
            boost: Boost::Reviewed(2),
            ..Mode::Work.recommended()
        };
        let mut v =
            json!({"trial":"a","measured":false,"applied_ac":25,"seconds":null,"until_exit":null});
        assert!(!receipt(plan, &v, None));
        v["applied_boost"] = json!(1);
        assert!(receipt(plan, &v, None));
    }
    #[test]
    fn policy_has_fixed_scope() {
        assert_eq!(
            read_rule(br#"{"rule":"games-balanced-ac-v1","original":33,"target":15}"#),
            Some((33, Plan::default()))
        );
        for n in [0, 15, 101] {
            assert!(
                read_rule(
                    &serde_json::to_vec(
                        &json!({"rule":"games-balanced-ac-v1","original":n,"target":15})
                    )
                    .unwrap()
                )
                .is_none()
            );
        }
        assert!(
            read_rule(br#"{"rule":"games-balanced-ac-v1","original":33,"target":10}"#).is_none()
        );
    }
    #[test]
    fn require_confirmed_power_and_improvement() {
        let mut p = json!({"preview":true,"measured":false,"seconds":null,"until_exit":null,"proposed_ac":15,"original_ac":33,"balanced_active":true,"ac_power":true,"class1_required":false,"current_ac1":null,"proposed_ac1":null});
        assert_eq!(
            eligibility(Plan::default(), &p, false),
            Ok((33, Plan::default()))
        );
        p["ac_power"] = Value::Null;
        assert_eq!(
            eligibility(Plan::default(), &p, false),
            Err(Status::Battery)
        );
        p["ac_power"] = json!(true);
        p["original_ac"] = json!(10);
        assert_eq!(
            eligibility(Plan::default(), &p, false),
            Err(Status::Already)
        );
        p["balanced_active"] = json!(false);
        assert_eq!(
            eligibility(Plan::default(), &p, false),
            Err(Status::OtherPlan)
        );
    }
    #[test]
    fn require_matching_trial_and_restore() {
        let a =
            json!({"trial":"a","measured":false,"applied_ac":15,"seconds":null,"until_exit":null});
        assert!(receipt(
            Plan {
                target: 15,
                ..Mode::Work.preset()
            },
            &a,
            None
        ));
        let b = json!({"trial":"a","reason":"completed","restored_ac_epp":33});
        assert!(restored(&a, &b, 33, Plan::default()));
        assert!(!restored(&a, &b, 25, Plan::default()));
        assert!(!restored(
            &a,
            &json!({"trial":"b","reason":"completed","restored_ac_epp":33}),
            33,
            Plan::default()
        ));
    }

    #[test]
    fn game_rules_preserve_only_supported_slider_values() {
        for target in 0..=100 {
            let data = rule_value(
                50,
                Plan {
                    target,
                    ..Plan::default()
                },
            )
            .to_string();
            let parsed = read_rule(data.as_bytes());
            if (5..=35).contains(&target) && target % 5 == 0 {
                assert_eq!(
                    parsed,
                    Some((
                        50,
                        Plan {
                            target,
                            ..Plan::default()
                        }
                    ))
                );
            } else {
                assert_eq!(parsed, None);
            }
        }
        for old in [0, 20, 25, 101] {
            assert_eq!(
                read_rule(
                    rule_value(
                        old,
                        Plan {
                            target: 25,
                            ..Plan::default()
                        }
                    )
                    .to_string()
                    .as_bytes()
                ),
                None
            );
        }
        let mut extended = rule_value(
            50,
            Plan {
                target: 25,
                ..Plan::default()
            },
        );
        extended["seconds"] = json!(180);
        assert_eq!(read_rule(extended.to_string().as_bytes()), None);
    }
    #[test]
    fn preview_and_receipt_match_selected_profile() {
        let plan = Plan {
            minutes: 3,
            remember: false,
            target: 10,
            ..Mode::Boost.preset()
        };
        let mut preview = json!({"preview":true,"measured":false,"seconds":180,"until_exit":null,"proposed_ac":10,"original_ac":33,"balanced_active":true,"ac_power":true,"class1_required":false,"current_ac1":null,"proposed_ac1":null});
        assert_eq!(eligibility(plan, &preview, false), Ok((33, plan)));
        preview["seconds"] = json!(600);
        assert_eq!(eligibility(plan, &preview, false), Err(Status::Unavailable));
        let mut a =
            json!({"trial":"a","measured":false,"applied_ac":10,"seconds":180,"until_exit":null});
        assert!(receipt(plan, &a, None));
        a["applied_ac"] = json!(15);
        assert!(!receipt(plan, &a, None));
        a["applied_ac"] = json!(10);
        a["seconds"] = json!(60);
        assert!(!receipt(plan, &a, None));
        let game = ProcessRow {
            pid: 42,
            started: 123,
            name: "cs2.exe".into(),
            executable: String::new(),
        };
        a["seconds"] = Value::Null;
        a["until_exit"] = json!([42, 123, "cs2.exe"]);
        let games = Plan {
            target: 10,
            ..Plan::default()
        };
        assert!(receipt(games, &a, Some(&game)));
        assert!(!receipt(plan, &a, Some(&game)));
        a["until_exit"][1] = json!(456);
        assert!(!receipt(games, &a, Some(&game)));
    }

    #[test]
    fn hybrid_profile_targets_and_legacy_consent() {
        for (mode, expected) in [
            (Mode::Games, (100, 15)),
            (Mode::Boost, (100, 5)),
            (Mode::Save, (100, 20)),
            (Mode::Work, (25, 25)),
        ] {
            let mut plan = mode.preset();
            assert_eq!(plan.targets(), (plan.target, None));
            plan.original_ac1 = Some(45);
            assert_eq!(plan.targets(), (expected.0, Some(expected.1)));
            let legacy = json!({"rule":"profile-balanced-ac-v5","mode":mode.key(),"original":33,"original_ac1":45,"target":plan.target,"target_ac1":plan.target});
            assert_eq!(
                read_rule(legacy.to_string().as_bytes()),
                (mode == Mode::Work).then_some((33, plan))
            );
            plan.original_ac1 = Some(2);
            if mode != Mode::Work {
                assert_eq!(plan.targets(), (100, Some(2)));
            }
        }
    }

    #[test]
    fn hybrid_preview_reviews_both_classes_and_rejects_stale_approvals() {
        let plan = Plan::default();
        let mut preview = json!({"preview":true,"measured":false,"seconds":null,"until_exit":null,
            "proposed_ac":100,"original_ac":15,"balanced_active":true,"ac_power":true,
            "class1_required":true,"current_ac1":33,"proposed_ac1":15});
        let reviewed = Plan {
            original_ac1: Some(33),
            ..plan
        };
        assert_eq!(eligibility(plan, &preview, false), Ok((15, reviewed)));
        assert_eq!(eligibility(reviewed, &preview, true), Ok((15, reviewed)));
        assert_eq!(eligibility(plan, &preview, true), Err(Status::ClassChanged));
        preview["original_ac"] = json!(100);
        preview["current_ac1"] = json!(15);
        assert_eq!(eligibility(plan, &preview, false), Err(Status::Already));
        assert_eq!(eligibility(reviewed, &preview, true), Err(Status::Changed));
        preview["current_ac1"] = json!(0);
        preview["proposed_ac1"] = json!(0);
        preview["original_ac"] = json!(35);
        assert!(eligibility(plan, &preview, false).is_ok());
        for (key, value) in [
            ("current_ac1", Value::Null),
            ("current_ac1", json!(101)),
            ("proposed_ac1", json!(10)),
            ("class1_required", Value::Null),
            ("class1_required", json!(false)),
        ] {
            let mut invalid = preview.clone();
            invalid[key] = value;
            assert_eq!(
                eligibility(plan, &invalid, false),
                Err(Status::ClassUnavailable)
            );
        }
    }

    #[test]
    fn hybrid_rules_bind_both_originals_and_the_exact_target_with_optional_boost() {
        for mode in Mode::ALL {
            for boost in [Boost::Keep, Boost::Reviewed(2)] {
                let plan = Plan {
                    original_ac1: Some(40),
                    boost,
                    ..mode.preset()
                };
                let data = rule_value(plan.target, plan);
                assert_eq!(data["rule"], "profile-balanced-ac-v6");
                assert_eq!(data["target"], plan.targets().0);
                assert_eq!(
                    read_rule(data.to_string().as_bytes()),
                    Some((plan.target, plan))
                );
                for (field, value) in [
                    ("original_ac1", json!(101)),
                    ("target_ac1", json!(0)),
                    ("rule", json!("profile-balanced-ac-v4")),
                ] {
                    let mut malformed = data.clone();
                    malformed[field] = value;
                    assert!(read_rule(malformed.to_string().as_bytes()).is_none());
                }
            }
        }
    }

    #[test]
    fn hybrid_requires_applied_and_restored_receipts_for_both_classes() {
        let plan = Plan {
            original_ac1: Some(60),
            ..Mode::Work.preset()
        };
        let mut a =
            json!({"trial":"a","measured":false,"applied_ac":25,"seconds":null,"until_exit":null});
        assert!(!receipt(plan, &a, None));
        a["applied_ac1"] = json!(25);
        assert!(receipt(plan, &a, None));
        let mut b = json!({"trial":"a","reason":"cancelled","restored_ac_epp":35});
        assert!(!restored(&a, &b, 35, plan));
        b["restored_ac_epp1"] = json!(35);
        assert!(!restored(&a, &b, 35, plan));
        b["restored_ac_epp1"] = json!(60);
        assert!(restored(&a, &b, 35, plan));
    }

    #[test]
    fn profiles_are_untimed_and_direction_checked_on_resume() {
        for mode in Mode::ALL {
            let plan = mode.preset();
            assert_eq!(plan.seconds(), None);
            assert!(plan.valid() && plan.remember);
            assert_eq!(
                read_rule(rule_value(50, plan).to_string().as_bytes()),
                Some((50, plan))
            );
            assert_eq!(
                read_rule(rule_value(plan.target, plan).to_string().as_bytes()),
                None
            );
            assert!(!Plan { minutes: 1, ..plan }.valid());
        }
        let save = Mode::Save.preset();
        assert!(!save.improves(90));
        assert!(!Mode::Work.preset().improves(10));
        let mut receipt_data =
            json!({"trial":"a","measured":false,"applied_ac":80,"seconds":null,"until_exit":null});
        assert!(receipt(save, &receipt_data, None));
        receipt_data["seconds"] = json!(60);
        assert!(!receipt(save, &receipt_data, None));
        assert_eq!(
            read_rule(br#"{"rule":"games-balanced-ac-v2","original":33,"target":15}"#),
            Some((33, Plan::default()))
        );
    }

    #[test]
    fn only_untimed_sessions_resume_after_verified_power_change() {
        let plan = Mode::Work.preset();
        let done = json!({"reason":"power_changed"});
        assert_eq!(session_end(plan, &done).unwrap(), End::PowerChanged);
        assert_eq!(
            session_end(
                Plan {
                    minutes: 3,
                    remember: false,
                    ..plan
                },
                &done
            )
            .unwrap(),
            End::Done
        );
        assert!(session_end(plan, &json!({"reason":"completed"})).is_err());
        assert!(session_end(plan, &json!({"reason":"unknown"})).is_err());
        assert_eq!(
            session_end(plan, &json!({"reason":"cancelled"})).unwrap(),
            End::Done
        );
    }
}
