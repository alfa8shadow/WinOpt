use super::*;

// The worker owns its input. Only the completion closure can touch desktop state.
type Completion = Box<dyn FnOnce(&mut WinOptApp) + Send>;
pub(super) type Pending = JoinHandle<Completion>;

impl WinOptApp {
    pub(super) fn work<T: Send + 'static>(
        &mut self,
        operation: impl FnOnce() -> T + Send + 'static,
        finish: impl FnOnce(&mut Self, T) + Send + 'static,
    ) {
        if self.pending.is_some() {
            return;
        }
        self.task_error = None;
        self.notice = None;
        match thread::Builder::new()
            .name("winopt-desktop-task".into())
            .spawn(move || -> Completion {
                let value = operation();
                Box::new(move |app| finish(app, value))
            }) {
            Ok(job) => self.pending = Some(job),
            Err(e) => self.task_error = Some(e.to_string()),
        }
    }
    pub(super) fn poll_work(&mut self, ctx: &egui::Context) {
        if self.pending.as_ref().is_some_and(|job| job.is_finished())
            && let Some(job) = self.pending.take()
        {
            match job.join() {
                Ok(finish) => finish(self),
                Err(_) => {
                    self.task_error = Some(
                        self.tr(
                            "Операция прервана. Проверьте состояние в восстановлении.",
                            "Operation interrupted. Check Restore Center.",
                        )
                        .into(),
                    )
                }
            }
        }
        if self.pending.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }
    pub(super) fn refresh_benchmark_processes(&mut self) {
        self.loaded_apps = true;
        self.work(processes, |app, result| match result {
            Ok(list) => {
                app.sweep.reset_background();
                app.benchmark_selected_process = None;
                app.benchmark_processes = list;
                app.capture_status = Some(format!(
                    "{} · {}",
                    app.tr("Процессов", "Processes"),
                    app.benchmark_processes.len()
                ));
            }
            Err(e) => app.capture_status = Some(e),
        });
    }
    pub(super) fn import_capture(&mut self) {
        let path = self.benchmark_path.trim().to_owned();
        self.timings = None;
        self.benchmark_frames = None;
        self.benchmark_summary = None;
        self.benchmark_error = None;
        if path.is_empty() {
            self.benchmark_error = Some(
                self.tr("Укажите файл PresentMon.", "Enter a PresentMon file path.")
                    .into(),
            );
            return;
        }
        let pid = self.benchmark_pid.trim().to_owned();
        let chain = self.benchmark_chain.trim().to_owned();
        let invalid = self.tr("Проверьте PID из файла.", "Check the recorded PID.");
        self.work(
            move || {
                let pid = (!pid.is_empty())
                    .then(|| pid.parse::<u32>())
                    .transpose()
                    .map_err(|_| invalid.to_owned())?;
                let format = if Path::new(&path)
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("json"))
                {
                    PresentMonFormat::Json
                } else {
                    PresentMonFormat::Csv
                };
                let (frames, timings) = read_timings_for(
                    &path,
                    format,
                    pid,
                    (!chain.is_empty()).then_some(chain.as_str()),
                )
                .map_err(|e| e.to_string())?;
                let summary =
                    FpsRecord::from_timed_frames(&frames, &timings).map_err(|e| e.to_string())?;
                Ok((frames, timings, summary))
            },
            |app, res| match res {
                Ok((frames, timings, summary)) => {
                    app.timings = Some(timings);
                    app.benchmark_frames = Some(frames);
                    app.benchmark_summary = Some(summary);
                }
                Err(e) => app.benchmark_error = Some(e),
            },
        );
    }
    pub(super) fn inspect_history(&mut self, close: Option<String>) {
        let basic = !self.prefs.expert;
        let path = self.restore_database_path.trim().to_owned();
        self.restore_report = None;
        self.restore_error = None;
        if path.is_empty() {
            self.restore_error = Some(
                self.tr(
                    "Укажите путь к существующей базе.",
                    "Enter an existing database path.",
                )
                .into(),
            );
            return;
        }
        self.work(
            move || {
                if basic
                    && close.is_none()
                    && !Path::new(&path).try_exists().map_err(|e| e.to_string())?
                {
                    return Ok(None);
                }
                if let Some(id) = close {
                    let _writer = winopt_recovery::writer::acquire().map_err(|e| e.to_string())?;
                    Storage::cancel_empty_intent(&path, &id, unix_ms()?)
                        .map_err(|e| e.to_string())?;
                }
                let db = Storage::open_read_only(&path).map_err(|e| e.to_string())?;
                detect_pending(&db).map(Some).map_err(|e| e.to_string())
            },
            |app, res| match res {
                Ok(Some(r)) => app.restore_report = Some(r),
                Ok(None) => {
                    app.notice = Some(
                        app.tr(
                            "В этой папке пока нет журнала изменений.",
                            "No change history in this folder yet.",
                        )
                        .into(),
                    )
                }
                Err(e) => app.restore_error = Some(e),
            },
        );
    }
    pub(super) fn run_action(&mut self, action: Option<Action>) {
        let mut task = Changes {
            ru: self.localizer.language() == Language::Russian,
            power_status: self.power_status.clone(),
            power_error: self.power_error.clone(),
            power_database_path: self.power_database_path.clone(),
            power_target_guid: self.power_target_guid.clone(),
            power_approved: self.power_approved,
            power_transaction_id: self.power_transaction_id.clone(),
            registry_transaction_id: self.registry_transaction_id.clone(),
            registry_hive: self.registry_hive.clone(),
            registry_key: self.registry_key.clone(),
            registry_value_name: self.registry_value_name.clone(),
            registry_kind: self.registry_kind.clone(),
            registry_value: self.registry_value.clone(),
            registry_database: self.registry_database.clone(),
            registry_approved: self.registry_approved,
            registry_status_text: self.registry_status_text.clone(),
        };
        let power = matches!(action, Some(Action::Power | Action::RestorePower));
        if power {
            self.power_approved = false;
        } else if action.is_some() {
            self.registry_approved = false;
        }
        self.work(
            move || {
                match action {
                    Some(Action::Power) => task.apply_power_plan_from_gui(),
                    Some(Action::RestorePower) => task.restore_power_plan_from_gui(),
                    Some(Action::Registry) => task.apply_registry_from_gui(),
                    Some(Action::RestoreRegistry) => task.rollback_registry_from_gui(),
                    None => task.inspect_registry_from_gui(),
                }
                task
            },
            move |app, task| {
                if power {
                    app.power_error = task.power_error;
                    app.power_status = task.power_status;
                    app.power_transaction_id = task.power_transaction_id;
                    if matches!(action, Some(Action::RestorePower)) {
                        app.restore_report = None;
                        if let Some(e) = &app.power_error {
                            app.task_error = Some(e.clone());
                        } else {
                            app.power_transaction_id = None;
                            app.notice = Some(
                                app.tr(
                                    "Исходные настройки питания восстановлены.",
                                    "Power settings restored.",
                                )
                                .into(),
                            );
                        }
                    } else if app.power_error.is_none() {
                        app.notice = Some(
                            app.tr(
                                "Параметр питания проверен. Откат доступен в оптимизаторе.",
                                "Power setting verified. Restore is available in Optimizer.",
                            )
                            .into(),
                        );
                    }
                } else {
                    app.registry_status_text = task.registry_status_text;
                    app.registry_transaction_id = task.registry_transaction_id;
                }
            },
        );
    }
}

pub(super) fn processes() -> Result<Vec<ProcessRow>, String> {
    let mut system = System::new().map_err(|e| e.to_string())?;
    system.refresh_processes(ProcessesToUpdate::All, true);
    let mut processes: Vec<_> = system
        .processes()
        .values()
        .filter_map(|process| {
            process.exe().map(|path| ProcessRow {
                started: process.start_time(),
                pid: process.pid().as_u32(),
                name: process.name().to_string_lossy().into_owned(),
                executable: path.display().to_string(),
            })
        })
        .collect();
    processes.sort_by(|left, right| {
        left.name
            .to_ascii_lowercase()
            .cmp(&right.name.to_ascii_lowercase())
            .then(left.pid.cmp(&right.pid))
    });

    Ok(processes)
}
struct Changes {
    ru: bool,
    power_status: Option<PowerPlanState>,
    power_error: Option<String>,
    power_database_path: String,
    power_target_guid: String,
    power_approved: bool,

    power_transaction_id: Option<String>,
    registry_transaction_id: Option<String>,
    registry_hive: String,
    registry_key: String,
    registry_value_name: String,
    registry_kind: String,
    registry_value: String,
    registry_database: String,
    registry_approved: bool,
    registry_status_text: Option<String>,
}
impl Changes {
    fn tr(&self, ru: &'static str, en: &'static str) -> &'static str {
        if self.ru { ru } else { en }
    }
    fn apply_power_plan_from_gui(&mut self) {
        self.power_error = None;
        if !self.power_approved {
            self.power_error = Some("Explicit approval is required.".to_owned());
            return;
        }
        self.power_approved = false;
        let _writer = match winopt_recovery::writer::acquire() {
            Ok(f) => f,
            Err(e) => {
                self.power_error = Some(e.to_string());
                return;
            }
        };
        let target = winopt_power::resolve_target(&self.power_target_guid).to_owned();
        let database = self.power_database_path.trim().to_owned();
        if target.is_empty() || database.is_empty() {
            self.power_error =
                Some("Target GUID and transaction database path are required.".to_owned());
            return;
        }
        let state = match get_state() {
            Ok(state) => state,
            Err(error) => {
                self.power_error = Some(error.to_string());
                return;
            }
        };
        if state.installed(&target).is_none() {
            self.power_status = Some(state);
            self.power_error = Some(
                self.tr(
                    "Выбранная схема недоступна.",
                    "Selected plan is unavailable.",
                )
                .to_owned(),
            );
            return;
        }
        let Some(original) = state.active_guid.clone() else {
            self.power_error = Some("No active power plan was reported.".to_owned());
            return;
        };
        if original.eq_ignore_ascii_case(&target) {
            self.power_status = Some(state);
            self.power_error = Some(
                self.tr("Схема уже активна.", "Target plan is already active.")
                    .to_owned(),
            );
            return;
        }
        let now = match unix_ms() {
            Ok(now) => now,
            Err(error) => {
                self.power_error = Some(error);
                return;
            }
        };
        let transaction_id = format!("power-{now}");
        let mut storage = match Storage::open(Path::new(&database)) {
            Ok(storage) => storage,
            Err(error) => {
                self.power_error = Some(error.to_string());
                return;
            }
        };
        let intent = TransactionIntent {
            transaction_id: transaction_id.clone(),
            description: format!("Set active power plan to {target}; original was {original}"),
            created_at_unix_ms: now,
        };
        let original_value = serde_json::json!(original);
        let proposed_value = serde_json::json!(target);
        if let Err(error) = storage.create_change(
            &intent,
            "power.active_scheme",
            &original_value,
            &proposed_value,
        ) {
            self.power_error = Some(error.to_string());
            return;
        }
        if !winopt_power::active_guid()
            .ok()
            .is_some_and(|id| id.eq_ignore_ascii_case(&original))
        {
            if let Err(e) = storage.cancel_before_write(&transaction_id, now) {
                self.power_error = Some(e.to_string());
                return;
            }
            self.power_error = Some("Could not confirm original plan. Nothing changed.".into());
            return;
        }
        if let Err(error) = set_active(&target) {
            let rollback = rollback_power_plan_gui(
                &mut storage,
                &transaction_id,
                &original_value,
                &proposed_value,
                now,
            );
            self.power_error = Some(match rollback {
                Ok(()) => format!("Power-plan apply failed: {error}; original plan restored."),
                Err(rollback_error) => {
                    format!("Power-plan apply failed: {error}; rollback failed: {rollback_error}")
                }
            });
            return;
        }
        let verified = match winopt_power::active_guid() {
            Ok(guid) => Some(guid),
            Err(error) => {
                let rollback = rollback_power_plan_gui(
                    &mut storage,
                    &transaction_id,
                    &original_value,
                    &proposed_value,
                    now,
                );
                self.power_error = Some(match rollback {
                    Ok(()) => format!(
                        "Power-plan verification could not run: {error}; original plan restored."
                    ),
                    Err(rollback_error) => format!(
                        "Power-plan verification could not run: {error}; rollback failed: {rollback_error}"
                    ),
                });
                return;
            }
        };
        if verified
            .as_deref()
            .map(|guid| guid.eq_ignore_ascii_case(&target))
            != Some(true)
        {
            let rollback = rollback_power_plan_gui(
                &mut storage,
                &transaction_id,
                &original_value,
                &proposed_value,
                now,
            );
            self.power_error = Some(match rollback {
                Ok(()) => "Power-plan verification failed; original plan restored.".to_owned(),
                Err(error) => {
                    format!("Power-plan verification failed; rollback also failed: {error}")
                }
            });
            return;
        }
        let applied_value = serde_json::json!(target);
        if let Err(error) = storage.record_setting_operation(
            &transaction_id,
            winopt_storage::SettingOperationInput {
                setting_id: "power.active_scheme",
                original_value: &original_value,
                proposed_value: &proposed_value,
                applied_value: Some(&applied_value),
                status: "applied_verified",
                recorded_at_unix_ms: unix_ms().unwrap_or(now),
            },
        ) {
            let rollback = rollback_power_plan_gui(
                &mut storage,
                &transaction_id,
                &original_value,
                &proposed_value,
                now,
            );
            self.power_error = Some(match rollback {
                Ok(()) => format!(
                    "Power-plan result could not be stored: {error}; original plan restored."
                ),
                Err(rollback_error) => format!(
                    "Power-plan result could not be stored: {error}; rollback failed: {rollback_error}"
                ),
            });
            return;
        }
        if let Err(error) = storage.mark_verified(&transaction_id, now) {
            let rollback = rollback_power_plan_gui(
                &mut storage,
                &transaction_id,
                &original_value,
                &proposed_value,
                now,
            );
            self.power_error = Some(match rollback {
                Ok(()) => {
                    format!("Could not verify transaction state: {error}; original plan restored.")
                }
                Err(rollback_error) => format!(
                    "Could not verify transaction state: {error}; rollback failed: {rollback_error}"
                ),
            });
            return;
        }
        if let Err(error) = storage.commit(&transaction_id, now) {
            let rollback = rollback_power_plan_gui(
                &mut storage,
                &transaction_id,
                &original_value,
                &proposed_value,
                now,
            );
            self.power_error = Some(match rollback {
                Ok(()) => format!("Could not commit transaction: {error}; original plan restored."),
                Err(rollback_error) => format!(
                    "Could not commit transaction: {error}; rollback failed: {rollback_error}"
                ),
            });
            return;
        }
        self.power_transaction_id = Some(transaction_id);
        self.power_status = get_state().ok();
    }

    fn restore_power_plan_from_gui(&mut self) {
        self.power_error = None;
        if !self.power_approved {
            self.power_error = Some("Explicit approval is required.".to_owned());
            return;
        }
        let database = self.power_database_path.trim().to_owned();
        let Some(transaction_id) = self.power_transaction_id.clone() else {
            self.power_error = Some("Transaction ID is required.".to_owned());
            return;
        };
        self.power_approved = false;
        self.power_error = restore_record(&database, &transaction_id, true).err();
        self.power_status = get_state().ok();
    }

    fn inspect_registry_from_gui(&mut self) {
        match WindowsRegistry.inspect(
            &self.registry_hive,
            &self.registry_key,
            &self.registry_value_name,
        ) {
            Ok(state) => {
                self.registry_status_text = Some(
                    serde_json::to_string_pretty(&state)
                        .unwrap_or_else(|_| "Registry state could not be serialized.".to_owned()),
                );
            }
            Err(error) => {
                self.registry_status_text = Some(format!("Registry inspection failed: {error}"));
            }
        }
    }

    fn rollback_registry_from_gui(&mut self) {
        let Some(transaction_id) = self.registry_transaction_id.clone() else {
            self.registry_status_text =
                Some("No Registry transaction ID is available for rollback.".to_owned());
            return;
        };
        if !self.registry_approved {
            self.registry_status_text = Some("Confirm the restore operation first.".into());
            return;
        }
        self.registry_approved = false;
        self.registry_status_text = Some(
            match restore_record(&self.registry_database, &transaction_id, false) {
                Ok(()) => "Original value verified.".into(),
                Err(e) => e,
            },
        );
    }

    fn apply_registry_from_gui(&mut self) {
        self.registry_status_text = None;
        if !self.registry_approved {
            self.registry_status_text = Some("Explicit Registry approval is required.".to_owned());
            return;
        }
        self.registry_approved = false;
        let _writer = match winopt_recovery::writer::acquire() {
            Ok(f) => f,
            Err(e) => {
                self.registry_status_text = Some(e.to_string());
                return;
            }
        };
        let proposed = match self.registry_kind.to_ascii_lowercase().as_str() {
            "dword" => match self.registry_value.parse::<u32>() {
                Ok(value) => RegistryData::U32(value),
                Err(error) => {
                    self.registry_status_text = Some(format!("Invalid REG_DWORD value: {error}"));
                    return;
                }
            },
            "qword" => match self.registry_value.parse::<u64>() {
                Ok(value) => RegistryData::U64(value),
                Err(error) => {
                    self.registry_status_text = Some(format!("Invalid REG_QWORD value: {error}"));
                    return;
                }
            },
            "sz" | "string" => RegistryData::String(self.registry_value.clone()),
            "expand_sz" | "expandstring" => RegistryData::ExpandString(self.registry_value.clone()),
            "binary" => match base64::Engine::decode(
                &base64::engine::general_purpose::STANDARD,
                self.registry_value.as_bytes(),
            ) {
                Ok(bytes) => RegistryData::Binary(bytes),
                Err(error) => {
                    self.registry_status_text =
                        Some(format!("Invalid base64 REG_BINARY value: {error}"));
                    return;
                }
            },
            kind => {
                self.registry_status_text = Some(format!("Unsupported GUI Registry kind: {kind}"));
                return;
            }
        };
        let original = match WindowsRegistry.inspect(
            &self.registry_hive,
            &self.registry_key,
            &self.registry_value_name,
        ) {
            Ok(state) => state,
            Err(error) => {
                self.registry_status_text =
                    Some(format!("Original Registry inspection failed: {error}"));
                return;
            }
        };
        let now = match unix_ms() {
            Ok(now) => now,
            Err(error) => {
                self.registry_status_text = Some(error);
                return;
            }
        };
        let transaction_id = format!("registry-{now}");
        let mut storage = match Storage::open(&self.registry_database) {
            Ok(storage) => storage,
            Err(error) => {
                self.registry_status_text =
                    Some(format!("Transaction database open failed: {error}"));
                return;
            }
        };
        let intent = TransactionIntent {
            transaction_id: transaction_id.clone(),
            description: format!(
                "Registry {}\\{}\\{}",
                original.hive, original.key, original.value_name
            ),
            created_at_unix_ms: now,
        };
        let ru = self.ru;
        self.registry_status_text = Some(
            match winopt_recovery::restore::apply_registry(
                &mut storage,
                &intent,
                &original,
                &proposed,
            ) {
                Ok(_) => {
                    self.registry_transaction_id = Some(transaction_id);
                    if ru {
                        "Значение реестра применено и проверено.".into()
                    } else {
                        "Registry value applied and verified.".into()
                    }
                }
                Err(winopt_recovery::restore::RestoreError::Conflict) if ru => {
                    "Значение изменилось до записи. WinOpt не менял его.".into()
                }
                Err(error) => error.to_string(),
            },
        );
    }
}
