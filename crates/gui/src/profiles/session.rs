use super::{Editor, PerformanceProfile, egui};
use std::{
    io::{self, BufRead, BufReader, Write},
    process::{ChildStdin, Stdio},
    sync::mpsc::{self, Receiver},
    thread::{self, JoinHandle},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Waiting,
    Detected,
    Changed,
    Unchanged,
    Skipped,
    Ended,
    Power,
    Closed,
}

fn event(line: &str) -> io::Result<State> {
    let value: serde_json::Value = serde_json::from_str(line)?;
    match value["event"].as_str() {
        Some("game_started") if value["preview"] == true => Ok(State::Detected),
        Some("game_started") if value["transaction"].is_string() => Ok(State::Changed),
        Some("game_started")
            if value["preview"] == false
                && value.get("transaction").is_some_and(|v| v.is_null()) =>
        {
            Ok(State::Unchanged)
        }
        Some("skipped") if value["game_running"] == true => Ok(State::Power),
        Some("skipped") => Ok(State::Skipped),
        Some("session_ended") => Ok(State::Ended),
        Some("waiting_for_power") => Ok(State::Power),
        Some("session_closed") => Ok(State::Closed),
        _ => Err(io::Error::other("unexpected session response")),
    }
}

impl State {
    fn text(self, ru: bool) -> &'static str {
        let (r, e) = match self {
            Self::Waiting => ("Ожидание программы", "Waiting for application"),
            Self::Detected => (
                "Программа обнаружена. Изменений нет.",
                "Application detected. No changes.",
            ),
            Self::Changed => ("Временная схема активна.", "Temporary plan active."),
            Self::Unchanged => ("Схема уже была активна.", "Plan was already active."),
            Self::Skipped => ("Программа не обнаружена.", "Application not detected."),
            Self::Ended => ("Сессия завершена.", "Session ended."),
            Self::Power => (
                "Питание от сети не подтверждено. Применение пропущено.",
                "AC power unconfirmed. Skipping application.",
            ),
            Self::Closed => ("Работа завершена.", "Finished."),
        };
        if ru { r } else { e }
    }
}

pub(super) struct Runner {
    pipe: Option<ChildStdin>,
    events: Receiver<State>,
    task: JoinHandle<io::Result<State>>,
    state: State,
    name: String,
    approved: bool,
    watch: bool,
}

impl Runner {
    pub(super) fn start(
        path: &str,
        profile: &PerformanceProfile,
        watch: bool,
        db: Option<&str>,
    ) -> io::Result<Self> {
        let mut command = crate::sweep::runner()?;
        command.arg("--game-session").arg(path).arg("--desktop");
        if watch {
            command.arg("--watch");
        }
        if let Some(path) = db {
            command.args(["--approved", "--database", path]);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let mut pipe = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("missing session input"))?;
        let output = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("missing session output"))?;
        serde_json::to_writer(&mut pipe, profile)?;
        pipe.write_all(b"\n")?;
        let (tx, events) = mpsc::channel();
        let task = thread::spawn(move || {
            let mut last = State::Waiting;
            let mut closed = false;
            for line in BufReader::new(output).lines() {
                let state = event(&line?)?;
                if state == State::Closed {
                    closed = true;
                    break;
                }
                if last != state {
                    last = state;
                    let _ = tx.send(state);
                }
            }
            let result = child.wait_with_output()?;
            if !result.status.success() || !closed {
                return Err(io::Error::other(
                    String::from_utf8_lossy(&result.stderr).trim().to_owned(),
                ));
            }
            Ok(last)
        });
        Ok(Self {
            pipe: Some(pipe),
            events,
            task,
            state: State::Waiting,
            name: profile.name.clone(),
            approved: db.is_some(),
            watch,
        })
    }

    pub(super) fn controls(&mut self, ui: &mut egui::Ui, ru: bool) {
        ui.strong(&self.name);
        ui.label(match (ru, self.approved) {
            (true, true) => "Временное переключение разрешено",
            (false, true) => "Temporary switching allowed",
            (true, false) => "Только наблюдение",
            (false, false) => "Observation only",
        });
        ui.label(self.state.text(ru));
        if self.watch {
            ui.small(if ru {
                "Наблюдение продолжается в трее до остановки или выхода из WinOpt."
            } else {
                "Watching continues in the tray until stopped or WinOpt exits."
            });
        }
        if self.pipe.is_none() {
            ui.label(if ru {
                "Остановка. Дождитесь завершения."
            } else {
                "Stopping. Wait for completion."
            });
        } else if ui.button(if ru { "Остановить" } else { "Stop" }).clicked() {
            self.pipe.take();
        }
    }
}

impl Editor {
    pub(crate) fn start_auto(
        &mut self,
        path: &str,
        p: &PerformanceProfile,
        db: &str,
    ) -> io::Result<()> {
        self.session = Some(Runner::start(path, p, true, Some(db))?);
        self.status.clear();
        Ok(())
    }
    pub(crate) fn stop_auto(&mut self) {
        if let Some(s) = self.session.as_mut() {
            s.pipe.take();
        }
    }
    pub(crate) fn auto_status(&self, ru: bool) -> &str {
        match &self.session {
            Some(s) if s.pipe.is_none() => {
                if ru {
                    "Остановка…"
                } else {
                    "Stopping…"
                }
            }
            Some(s) if s.state == State::Ended => State::Waiting.text(ru),
            Some(s) => s.state.text(ru),
            None => &self.status,
        }
    }

    pub(crate) fn running(&self) -> bool {
        self.session.is_some()
    }

    pub(crate) fn poll(&mut self, ru: bool) -> bool {
        let Some(active) = self.session.as_mut() else {
            return false;
        };
        for state in active.events.try_iter() {
            active.state = state;
        }
        if !active.task.is_finished() {
            return false;
        }
        let Some(active) = self.session.take() else {
            return false;
        };
        let failure = if ru {
            "Завершение не подтверждено. Проверьте профиль и журнал восстановления."
        } else {
            "Completion unverified. Check the profile and recovery history."
        };
        self.status = match active.task.join() {
            Ok(Ok(state))
                if !active.watch
                    && matches!(state, State::Detected | State::Skipped | State::Power) =>
            {
                state.text(ru).into()
            }
            Ok(Ok(_)) if active.approved => if ru {
                "Сессия закрыта. Временных изменений не осталось."
            } else {
                "Session closed. No temporary changes remain."
            }
            .into(),
            Ok(Ok(_)) => if ru {
                "Наблюдение остановлено. Изменений нет."
            } else {
                "Observation stopped. No changes."
            }
            .into(),
            Ok(Err(error)) => format!("{failure} {error}"),
            Err(_) => failure.into(),
        };
        true
    }
}

#[test]
fn distinguishes_preview_no_op_and_temporary_change() {
    assert_eq!(
        event(r#"{"event":"game_started","preview":true}"#).unwrap(),
        State::Detected
    );
    assert_eq!(
        event(r#"{"event":"game_started","preview":false,"transaction":null}"#).unwrap(),
        State::Unchanged
    );
    assert_eq!(
        event(r#"{"event":"game_started","preview":false,"transaction":"power-1"}"#).unwrap(),
        State::Changed
    );
    assert!(event(r#"{"event":"game_started"}"#).is_err());
}
