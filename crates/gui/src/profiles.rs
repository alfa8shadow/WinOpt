use super::*;
mod session;
use winopt_profiles::{
    PROFILE_SCHEMA_VERSION, PerformanceProfile, ProfileKind, ProfileStoreError, built_in_profiles,
    create_profile, load_profile,
};

#[derive(Default)]
pub(super) struct Editor {
    session: Option<session::Runner>,
    watch: bool,
    temporary: bool,
    path: String,
    name: String,
    exe: String,
    plan: String,
    reviewed: Option<PerformanceProfile>,
    status: String,
}

impl Editor {
    fn draft(&self, stamp: u64) -> Option<PerformanceProfile> {
        let exe = self.exe.trim();
        if self.name.trim().is_empty()
            || self.plan.is_empty()
            || !Path::new(exe).is_absolute()
            || !Path::new(exe)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        {
            return None;
        }
        Some(PerformanceProfile {
            schema_version: PROFILE_SCHEMA_VERSION,
            id: format!("custom-{stamp}"),
            kind: ProfileKind::Custom,
            name: self.name.trim().into(),
            power_plan_guid: Some(self.plan.clone()),
            executable_paths: vec![exe.into()],
        })
    }

    fn preview(&mut self, profile: Result<PerformanceProfile, ProfileStoreError>, ru: bool) {
        self.reviewed = None;
        self.status = match profile {
            Ok(profile) => {
                self.reviewed = Some(profile);
                String::new()
            }
            Err(ProfileStoreError::Io(e)) if e.kind() == std::io::ErrorKind::AlreadyExists => if ru
            {
                "Файл уже существует. Выберите другое имя."
            } else {
                "File already exists. Choose another name."
            }
            .into(),
            Err(e) => {
                if ru {
                    format!("Проверьте путь и содержимое профиля. {e}")
                } else {
                    format!("Check the profile path and contents. {e}")
                }
            }
        };
    }

    fn save(&mut self, profile: PerformanceProfile, ru: bool) {
        let result = create_profile(self.path.trim(), &profile).map(|()| profile);
        self.preview(result, ru);
        if self.reviewed.is_some() {
            self.status = if ru {
                "Профиль сохранён. Настройки не изменены."
            } else {
                "Profile saved. Settings unchanged."
            }
            .into();
        }
    }

    fn reviewed_plan(&self, current: &PerformanceProfile) -> Option<String> {
        self.reviewed
            .as_ref()
            .filter(|previous| *previous == current)?
            .power_plan_guid
            .clone()
    }
}

impl WinOptApp {
    pub(super) fn profiles(&mut self, ui: &mut egui::Ui) {
        let ru = self.localizer.language() == Language::Russian;
        self.introduction(ui, self.localizer.text(TextKey::ProfilesDescription));
        let tr = |a: &'static str, b: &'static str| if ru { a } else { b };
        if self.automatic_active() {
            ui.label(self.tr(
                "Сейчас работает игровой режим. Перед сменой профиля остановите его.",
                "Stop game mode before switching profiles.",
            ));
            if ui
                .button(self.tr("К игровому режиму", "Open game mode"))
                .clicked()
            {
                self.manual = false;
                self.selected_section = Section::Optimizer;
            }
            return;
        }
        let idle = !self.busy();
        let edit = &mut self.profile_editor;
        if let Some(session) = &mut edit.session {
            session.controls(ui, ru);
            return;
        }
        ui.label(tr(
            "Перетащите сюда приложение (.exe) для нового профиля или готовый профиль (.json).",
            "Drop an application (.exe) for a new profile or an existing profile (.json) here.",
        ));
        if let Some(path) = ui
            .ctx()
            .input(|i| i.raw.dropped_files.first().and_then(|f| f.path.clone()))
        {
            edit.temporary = false;
            edit.reviewed = None;
            edit.status.clear();
            self.profile_approved = false;
            if path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("exe"))
            {
                edit.exe = path.display().to_string();
                edit.name = path
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                edit.path.clear();
                edit.plan.clear();
            } else if path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("json"))
            {
                edit.path = path.display().to_string();
                edit.preview(load_profile(&path), ru);
            } else {
                edit.status = tr(
                    "Нужен файл .exe или .json.",
                    "Choose an .exe or .json file.",
                )
                .into();
            }
        }
        ui.heading(tr("Файл профиля", "Profile file"));
        ui.label(tr("Путь к файлу .json", "Path to .json file"));
        if ui.text_edit_singleline(&mut edit.path).changed() {
            self.profile_approved = false;
            edit.temporary = false;
            edit.reviewed = None;
            edit.status.clear();
        }
        if ui.button(tr("Открыть профиль", "Open profile")).clicked() {
            self.profile_approved = false;
            edit.temporary = false;
            edit.preview(load_profile(edit.path.trim()), ru);
        }
        if edit.path.is_empty()
            && ui
                .button(tr("Подставить имя нового файла", "Suggest a new file name"))
                .clicked()
        {
            match unix_ms() {
                Ok(t) => edit.path = format!("winopt-profile-{t}.json"),
                Err(e) => edit.status = e,
            }
        }
        let json_path = Path::new(edit.path.trim())
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"));
        ui.collapsing(
            tr("Встроенные шаблоны", "Built-in templates"),
            |ui| {
                for template in built_in_profiles() {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(&template.name);
                        if let Some(guid) = &template.power_plan_guid {
                            ui.small(guid);
                            if ui
                                .add_enabled(
                                    json_path,
                                    egui::Button::new(tr("Сохранить шаблон", "Save template")),
                                )
                                .clicked()
                            {
                                self.profile_approved = false;
                                edit.temporary = false;
                                edit.save(template, ru);
                            }
                        } else {
                            ui.small(tr("Нет доступных действий", "No supported actions"));
                        }
                    });
                }
            },
        );
        ui.add_space(12.);
        let title = tr("Создать профиль программы", "Create application profile");
        egui::CollapsingHeader::new(title).default_open(true).show(ui, |ui| {
            ui.label(tr("Название профиля","Profile name"));
            let mut changed = ui.text_edit_singleline(&mut edit.name).changed();
            ui.label(tr("Полный путь к .exe","Full path to .exe"));
            changed |= ui.text_edit_singleline(&mut edit.exe).changed();
            if let Some(row) = self.benchmark_selected_process.and_then(|i|self.benchmark_processes.get(i)) {
                let use_game = tr("Подставить из бенчмарка","Use Benchmark selection");
                if ui.button(format!("{use_game} · {}", row.name)).clicked() {
                    edit.exe.clone_from(&row.executable);
                    if edit.name.trim().is_empty() {
                        edit.name.clone_from(&row.name);
                    }
                    changed = true;
                }
            }
            ui.label(tr("Схема питания Windows","Windows power plan"));
            if let Some(state) = &self.power_status {
                for plan in &state.plans {
                    changed |= ui.radio_value(&mut edit.plan, plan.guid.clone(), &plan.name).changed();
                }
            }
            if changed {
                self.profile_approved = false;
                edit.temporary = false;
                edit.reviewed = None;
                edit.status.clear();
            }
            let installed = self.power_status.as_ref().and_then(|state|state.installed(&edit.plan)).is_some();
            let valid = json_path && installed && edit.draft(0).is_some();
            ui.small(tr(
                "Укажите новый файл .json. В нём сохранится путь к программе. Автозапуск настраивается отдельно.",
                "Choose a new .json file. It will contain the application path. Automatic activation is configured separately."
            ));
            let save = egui::Button::new(tr("Сохранить новый профиль","Save new profile"));
            if ui.add_enabled(valid, save).clicked() {
                self.profile_approved = false;
                edit.temporary = false;
                match unix_ms() {
                    Ok(stamp) => if let Some(profile)=edit.draft(stamp) {
                        edit.save(profile, ru);
                    },
                    Err(error) => edit.status=error,
                }
            }
        });
        if !edit.status.is_empty() {
            ui.label(&edit.status);
        }
        let Some(profile) = edit.reviewed.as_ref() else {
            return;
        };
        ui.separator();
        ui.strong(format!(
            "{} · {}",
            tr("Профиль из файла", "Profile from file"),
            profile.name
        ));
        for exe in &profile.executable_paths {
            ui.label(exe);
        }
        let Some(plan) = profile
            .power_plan_guid
            .as_deref()
            .and_then(|id| self.power_status.as_ref()?.installed(id))
        else {
            ui.label(tr(
                "Нет доступной схемы для применения. Обновите список в оптимизаторе.",
                "No available plan to apply. Refresh the list in Optimizer.",
            ));
            return;
        };
        ui.label(format!("{} · {}", plan.name, plan.guid));
        ui.label(tr("База восстановления", "Recovery database"));
        if ui
            .text_edit_singleline(&mut self.power_database_path)
            .changed()
        {
            self.profile_approved = false;
            edit.temporary = false;
            self.power_approved = false;
        }
        if !profile.executable_paths.is_empty() {
            ui.separator();
            ui.strong(tr("Временная сессия", "Temporary session"));
            ui.small(tr("Приложение не запускается автоматически. Проверка каждые 15 с. Временная схема действует для всей системы при питании от сети. После двух проверок без игры, отключения питания или остановки выполняется откат.", "Start the application yourself. Checks run every 15 s. The temporary system-wide plan requires AC power. Restoration follows two missed checks, loss of AC or stopping the session."));
            if ui
                .checkbox(
                    &mut edit.watch,
                    tr(
                        "Ждать запуска и повторять для следующих сессий",
                        "Wait for launch and repeat for subsequent sessions",
                    ),
                )
                .changed()
            {
                edit.temporary = false;
                self.profile_approved = false;
            }
            if ui
                .checkbox(
                    &mut edit.temporary,
                    tr(
                        "Разрешаю временную смену схемы в этом режиме",
                        "Allow temporary power changes for this mode",
                    ),
                )
                .changed()
            {
                self.profile_approved = false;
            }
            let label = match (ru, edit.temporary, edit.watch) {
                (true, false, false) => "Проверить запуск без изменений",
                (false, false, false) => "Check running status without changes",
                (true, false, true) => "Наблюдать без изменений",
                (false, false, true) => "Watch without changes",
                (true, true, false) => "Применить до выхода из программы",
                (false, true, false) => "Apply until application exit",
                (true, true, true) => "Наблюдать с временным переключением",
                (false, true, true) => "Watch with temporary switching",
            };
            let db = self.power_database_path.trim();
            if ui
                .add_enabled(
                    idle && !self.capture_running && (!edit.temporary || !db.is_empty()),
                    egui::Button::new(label),
                )
                .clicked()
            {
                self.profile_approved = false;
                self.power_approved = false;
                let approved = std::mem::take(&mut edit.temporary);
                match session::Runner::start(
                    edit.path.trim(),
                    profile,
                    edit.watch,
                    approved.then_some(db),
                ) {
                    Ok(runner) => {
                        edit.session = Some(runner);
                        edit.status.clear();
                    }
                    Err(error) => edit.status = error.to_string(),
                }
                return;
            }
            ui.separator();
        }
        ui.label(tr("Ручное применение меняет схему для всей Windows до отката, даже после выхода из игры.","Manual application changes the Windows power plan system-wide until restored, including after the game exits."));
        if ui
            .checkbox(
                &mut self.profile_approved,
                tr(
                    "Разрешаю применить показанную схему",
                    "I approve the displayed power plan",
                ),
            )
            .changed()
        {
            edit.temporary = false;
        }
        if ui
            .add_enabled(
                self.profile_approved && !self.capture_running && idle,
                egui::Button::new(tr("Применить профиль", "Apply profile")),
            )
            .clicked()
        {
            self.profile_approved = false;
            edit.temporary = false;
            let current = load_profile(edit.path.trim());
            let Some(guid) = current.as_ref().ok().and_then(|p| edit.reviewed_plan(p)) else {
                edit.reviewed = None;
                edit.status = tr(
                    "Файл изменился или недоступен. Откройте его заново.",
                    "File changed or unavailable. Open it again.",
                )
                .into();
                return;
            };
            self.power_target_guid = guid;
            self.power_approved = true;
            edit.status.clear();
            self.run_action(Some(Action::Power));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn custom_profile_requires_absolute_exe_and_matches_reviewed_contents() {
        let mut editor = Editor {
            name: "Test game".into(),
            plan: winopt_power::BALANCED_GUID.into(),
            exe: "relative.exe".into(),
            ..Default::default()
        };
        assert!(editor.draft(1).is_none());
        editor.exe = std::env::temp_dir().join("game.exe").display().to_string();
        let mut profile = editor.draft(1).unwrap();
        editor.preview(Ok(profile.clone()), false);
        assert_eq!(editor.reviewed_plan(&profile), profile.power_plan_guid);
        profile.executable_paths.clear();
        assert!(editor.reviewed_plan(&profile).is_none());
        profile.power_plan_guid = None;
        assert!(editor.reviewed_plan(&profile).is_none());
    }
}
