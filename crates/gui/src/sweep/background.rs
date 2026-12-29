use super::{Output, ProcessRow, Sweep, egui, runner};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Selection {
    game: u32,
    game_start: u64,
    job: u32,
    job_start: u64,
    seconds: u32,
}
impl Selection {
    fn new(game: &ProcessRow, job: &ProcessRow, seconds: u32) -> Self {
        Self {
            game: game.pid,
            game_start: game.started,
            job: job.pid,
            job_start: job.started,
            seconds,
        }
    }
    fn matches_preview(self, r: &Value, approved: bool) -> bool {
        r["event"] == "preview"
            && r["game_pid"] == self.game
            && r["job_pid"] == self.job
            && r["seconds"] == self.seconds
            && r["approved"] == approved
            && r["original"] == "Normal"
            && r["proposed"] == "BelowNormal"
    }
}

pub(super) struct Picker {
    index: Option<usize>,
    seconds: u32,
    reviewed: Option<Selection>,
    pending: Option<(Selection, bool)>,
}
impl Default for Picker {
    fn default() -> Self {
        Self {
            index: None,
            seconds: 60,
            reviewed: None,
            pending: None,
        }
    }
}
impl Picker {
    pub(super) fn running(&self) -> bool {
        self.pending.is_some()
    }
    pub(super) fn progress(&self, ru: bool, cancel: bool) -> String {
        let Some((selection, apply)) = self.pending else {
            return String::new();
        };
        match (ru, apply, cancel) {
            (true, false, _) => "Проверяем процессы без изменения приоритета…".into(),
            (false, false, _) => "Checking processes without changing priority…".into(),
            (true, true, true) => "Отмена. Дождитесь проверки восстановления.".into(),
            (false, true, true) => "Cancelling. Wait for restore verification.".into(),
            (true, true, false) => format!(
                "Проба приоритета · PID {} · до {} с",
                selection.job, selection.seconds
            ),
            (false, true, false) => format!(
                "Priority trial · PID {} · up to {} s",
                selection.job, selection.seconds
            ),
        }
    }

    pub(super) fn finish(&mut self, out: Option<Output>, cancelled: bool, ru: bool) -> String {
        let Some((selected, apply)) = self.pending.take() else {
            return String::new();
        };
        self.reviewed = None;
        let failure = match (ru, apply) {
            (true, true) => {
                "Результат не подтверждён. Проверьте приоритет задачи в диспетчере задач."
            }
            (false, true) => "Unverified result. Check job priority in Task Manager.",
            (true, false) => "Проверка не пройдена. Обновите список процессов и проверьте права.",
            (false, false) => "Preview failed. Refresh the process list and check permissions.",
        };
        let Some(output) = out else {
            return failure.into();
        };
        if !output.status.success() {
            return format!(
                "{failure} {}",
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        let Ok(events) = serde_json::Deserializer::from_slice(&output.stdout)
            .into_iter::<Value>()
            .collect::<Result<Vec<_>, _>>()
        else {
            return failure.into();
        };
        match events.as_slice() {
            [preview] if !apply && !cancelled && selected.matches_preview(preview, false) => {
                self.reviewed = Some(selected);
                if ru {
                    "Проверка пройдена. Приоритет пока не изменён."
                } else {
                    "Preview verified. Priority unchanged."
                }
            }
            [preview, started, end]
                if apply
                    && selected.matches_preview(preview, true)
                    && started["event"] == "trial_started" =>
            {
                match (ru, end["event"].as_str()) {
                    (true, Some("restored_verified")) => "Приоритет восстановлен и проверен.",
                    (false, Some("restored_verified")) => "Priority restored and verified.",
                    (true, Some("job_exited")) => {
                        "Фоновая задача завершилась. Временный приоритет больше не действует."
                    }
                    (false, Some("job_exited")) => {
                        "The job exited. Its temporary priority no longer applies."
                    }
                    _ => failure,
                }
            }
            [_] if !apply && cancelled => {
                if ru {
                    "Проверка отменена."
                } else {
                    "Preview cancelled."
                }
            }
            _ => failure,
        }
        .into()
    }
}
impl Sweep {
    pub(crate) fn reset_background(&mut self) {
        if !self.background.running() {
            self.background = Picker::default();
        }
    }
    pub(super) fn background_controls(
        &mut self,
        ui: &mut egui::Ui,
        ru: bool,
        game: &ProcessRow,
        processes: &[ProcessRow],
        capturing: bool,
    ) {
        egui::CollapsingHeader::new(if ru{"Приоритет фоновой задачи"}else{"Background job priority"}).show(ui,|ui|{
            ui.label(if ru{"Только для архиватора или кодировщика, который может работать медленнее. Не выбирайте запись игры или трансляцию. Приоритет игры не изменится."}else{"Only for archiving or encoding jobs that can run slower. Avoid game recording and streaming. Game priority stays unchanged."});
            let mut found=false;
            for (index,row) in processes.iter().enumerate(){
                if row.pid==game.pid || !winopt_optimizer::supports_background_trial(&row.name){continue;}
                found=true;
                if ui.selectable_label(self.background.index==Some(index),format!("{} · PID {}",row.name,row.pid)).on_hover_text(&row.executable).clicked(){
                    self.background.index=Some(index);
                    self.background.reviewed=None;
                    self.status.clear();
                }
            }
            if !found{
                ui.label(if ru{"Нет задач 7-Zip, HandBrakeCLI или FFmpeg. Обновите список в бенчмарке и снова выберите игру."}else{"No 7-Zip, HandBrakeCLI or FFmpeg jobs. Refresh processes in Benchmark and reselect the game."});
            }
            let Some(job)=self.background.index.and_then(|i|processes.get(i)) else{return};
            if ui.add(egui::Slider::new(&mut self.background.seconds,10..=600).text(if ru{"Секунды"}else{"Seconds"})).changed(){
                self.background.reviewed=None;
                self.status.clear();
            }
            let selection=Selection::new(game,job,self.background.seconds);
            let apply=self.background.reviewed==Some(selection);
            let button=match (ru,apply){
                (true,false)=>"Проверить без изменений",
                (false,false)=>"Preview without changes",
                (true,true)=>"Временно снизить приоритет",
                (false,true)=>"Temporarily lower priority",
            };
            if apply{
                ui.strong(format!("{} · PID {} · Normal → BelowNormal · {} {}",job.name,job.pid,selection.seconds,if ru{"с"}else{"s"}));
                ui.label(if ru{"Автооткат при выходе из игры, отмене или по таймеру. Не завершайте вспомогательный PowerShell принудительно."}else{"Restores on game exit, cancellation or timeout. Do not force-close the PowerShell helper."});
            }
            if ui.add_enabled(!capturing && game.started!=0 && job.started!=0,egui::Button::new(button)).clicked(){
                self.background.reviewed=None;
                let launch=(||->std::io::Result<()>{
                    let mut cmd=runner()?;
                    cmd.arg("--background-trial").arg(selection.game.to_string()).arg(selection.job.to_string()).arg(&job.name)
                        .arg("--seconds").arg(selection.seconds.to_string()).arg("--expect-starts")
                        .arg(selection.game_start.to_string()).arg(selection.job_start.to_string());
                    if apply{cmd.arg("--approved");}
                    self.start(cmd)
                })();
                match launch{
                    Ok(())=>{self.background.pending=Some((selection,apply));self.approved=false;}
                    Err(error)=>self.status=error.to_string()
                }
            }
        });
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn approval_is_scoped_to_the_reviewed_processes_and_duration() {
        let s = Selection {
            game: 100,
            job: 101,
            game_start: 1,
            job_start: 2,
            seconds: 60,
        };
        let event = serde_json::json!({"event":"preview","game_pid":100,"job_pid":101,"seconds":60,"approved":false,"original":"Normal","proposed":"BelowNormal"});
        assert!(s.matches_preview(&event, false));
        assert!(!s.matches_preview(&event, true));
        assert!(!Selection { seconds: 120, ..s }.matches_preview(&event, false));
        assert_ne!(s, Selection { job_start: 3, ..s });
    }
    #[test]
    #[cfg(windows)]
    fn preview_requires_complete_output_and_cancel_clears_approval() {
        use std::os::windows::process::ExitStatusExt;
        let s = Selection {
            game: 100,
            job: 101,
            game_start: 1,
            job_start: 2,
            seconds: 60,
        };
        let preview = serde_json::json!({"event":"preview","game_pid":100,"job_pid":101,"seconds":60,"approved":false,"original":"Normal","proposed":"BelowNormal"});
        let output = |v: String| {
            Some(Output {
                status: std::process::ExitStatus::from_raw(0),
                stdout: v.into_bytes(),
                stderr: Vec::new(),
            })
        };
        let mut picker = Picker {
            pending: Some((s, false)),
            ..Default::default()
        };
        picker.finish(output(preview.to_string()), false, true);
        assert_eq!(picker.reviewed, Some(s));
        picker.pending = Some((s, false));
        picker.finish(output(preview.to_string()), true, true);
        assert_eq!(picker.reviewed, None);
        let mut applied = preview;
        applied["approved"] = true.into();
        let partial = format!(
            "{applied}\r\n{}",
            serde_json::json!({"event":"trial_started"})
        );
        picker.pending = Some((s, true));
        assert!(
            picker
                .finish(output(partial.clone()), false, false)
                .contains("Unverified")
        );
        picker.pending = Some((s, true));
        let full = format!(
            "{partial}\r\n{}",
            serde_json::json!({"event":"restored_verified"})
        );
        assert!(
            picker
                .finish(output(full), true, false)
                .contains("restored and verified")
        );
    }
}
