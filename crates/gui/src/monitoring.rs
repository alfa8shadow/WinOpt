//! A paused monitor blocks on a command, without a periodic wake-up.
//! The last sender belongs to the window. Closing it disconnects the worker.
use super::{GpuSampler, NetworkSampler, TelemetryReading, TelemetrySampler, egui};
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        mpsc::{self, RecvTimeoutError, Sender},
    },
    thread,
    time::{Duration, Instant, SystemTime},
};

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
struct Schedule {
    seconds: u64,
    gpu: bool,
    generation: u64,
}

impl Schedule {
    fn change(&mut self, seconds: u64, gpu: bool) -> bool {
        let gpu = seconds != 0 && gpu;
        if (self.seconds, self.gpu) == (seconds, gpu) {
            return false;
        }
        self.seconds = seconds;
        self.gpu = gpu;
        self.generation = self.generation.wrapping_add(1);
        true
    }
}

// Keep the newest history even when the visible page has no live charts.
// The worker never holds the lock while polling hardware or waking the UI.
#[derive(Default)]
struct Inbox {
    queue: VecDeque<TelemetryReading>,
    generation: u64,
    live_view: bool,
    last_ok: Option<bool>,
}
impl Inbox {
    fn push(&mut self, generation: u64, reading: TelemetryReading) -> bool {
        if generation != self.generation {
            return false;
        }
        let ok = reading.telemetry.is_ok();
        let changed = self.last_ok.replace(ok) != Some(ok);
        if self.queue.len() == super::HISTORY_LIMIT {
            self.queue.pop_front();
        }
        self.queue.push_back(reading);
        changed || self.live_view
    }
}

pub(super) struct Controller {
    schedule: Schedule,
    commands: Sender<Schedule>,
    samples: Arc<Mutex<Inbox>>,
}

impl Controller {
    pub fn start(context: egui::Context) -> std::io::Result<Self> {
        let (commands, rx) = mpsc::channel();
        let samples = Arc::new(Mutex::new(Inbox::default()));
        let inbox = Arc::clone(&samples);
        let publish = move |generation, reading| {
            let wake = inbox
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(generation, reading);
            if wake {
                context.request_repaint();
            }
        };
        thread::Builder::new()
            .name("winopt-telemetry".into())
            .spawn(move || {
                let mut gpu: Option<GpuSampler> = None;
                let mut telemetry: Option<TelemetrySampler> = None;
                let mut network: Option<NetworkSampler> = None;
                let started = Instant::now();
                let Ok(mut schedule): Result<Schedule, _> = rx.recv() else {
                    return;
                };
                loop {
                    // Coalesce focus changes while drivers or storage were busy.
                    for newer in rx.try_iter() {
                        schedule = newer;
                    }
                    if !schedule.gpu
                        && let Some(sampler) = gpu.as_mut()
                    {
                        sampler.suspend();
                    }
                    if schedule.seconds == 0 {
                        let Ok(next) = rx.recv() else { return };
                        schedule = next;
                        continue;
                    }
                    // A new interval starts with fresh deltas. Discard any work
                    // performed in the game or tray while sampling was paused.
                    if let Some(sampler) = telemetry.as_mut() {
                        let _ = sampler.sample();
                    } else {
                        match TelemetrySampler::new() {
                            Ok(sampler) => telemetry = Some(sampler),
                            Err(error) => {
                                publish(
                                        schedule.generation,
                                        TelemetryReading {
                                            frequency: None,
                                            sampled_at: SystemTime::now(),
                                            elapsed_seconds: started.elapsed().as_secs_f64(),
                                            telemetry: Err(error.to_string()),
                                            gpu: None,
                                            network: Err(
                                                "Network telemetry was not initialized".into()
                                            ),
                                        },
                                    );
                                let Ok(next) = rx.recv() else { return };
                                schedule = next;
                                continue;
                            }
                        }
                    }
                    if let Some(sampler) = network.as_mut() {
                        let _ = sampler.sample();
                    } else {
                        network = NetworkSampler::new().ok();
                    }
                    let period = Duration::from_secs(schedule.seconds);
                    let mut next = Instant::now() + period;
                    loop {
                        match rx.recv_timeout(next.saturating_duration_since(Instant::now())) {
                            Ok(change) => {
                                schedule = change;
                                break;
                            }
                            Err(RecvTimeoutError::Disconnected) => return,
                            Err(RecvTimeoutError::Timeout) => {}
                        }
                        let Some(sampler) = telemetry.as_mut() else {
                            return;
                        };
                        let telemetry = sampler.sample().map_err(|e| e.to_string());
                        let reading = TelemetryReading {
                            frequency: telemetry
                                .as_ref()
                                .ok()
                                .and_then(|_| sampler.first_cpu_frequency_mhz()),
                            sampled_at: SystemTime::now(),
                            elapsed_seconds: started.elapsed().as_secs_f64(),
                            telemetry,
                            network: network
                                .as_mut()
                                .map(|n| n.sample())
                                .ok_or_else(|| "Network telemetry unavailable".to_owned()),
                            gpu: schedule
                                .gpu
                                .then(|| gpu.get_or_insert_with(GpuSampler::new).sample()),
                        };
                        publish(schedule.generation,reading);
                        next += period;
                        if next <= Instant::now() {
                            next = Instant::now() + period;
                        }
                    }
                }
            })?;
        Ok(Self {
            commands,
            samples,
            schedule: Schedule::default(),
        })
    }

    pub fn configure(&mut self, seconds: u64, gpu: bool) -> bool {
        if !self.schedule.change(seconds, gpu) {
            return false;
        }
        {
            let mut inbox = self.samples.lock().unwrap_or_else(|e| e.into_inner());
            inbox.queue.clear();
            inbox.generation = self.schedule.generation;
            inbox.last_ok = None;
        }
        let _ = self.commands.send(self.schedule);
        true
    }
    pub fn paused(&self) -> bool {
        self.schedule.seconds == 0
    }
    pub fn collect(&self, live_view: bool, history: &mut VecDeque<TelemetryReading>) {
        let mut inbox = self.samples.lock().unwrap_or_else(|e| e.into_inner());
        inbox.live_view = live_view;
        if !self.paused() {
            for reading in inbox.queue.drain(..) {
                if history.len() == super::HISTORY_LIMIT {
                    history.pop_front();
                }
                history.push_back(reading);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "read-only live CPU, disk and network observation"]
    fn headless_monitor_resumes_with_fresh_counters_without_gpu_polling() {
        let mut controller = Controller::start(egui::Context::default()).unwrap();
        controller.configure(2, false);
        let wait = |c: &Controller, timeout: Duration| {
            let start = Instant::now();
            let mut history = VecDeque::new();
            while start.elapsed() < timeout {
                c.collect(true, &mut history);
                if let Some(reading) = history.pop_front() {
                    return Some(reading);
                }
                thread::sleep(Duration::from_millis(20));
            }
            None
        };
        let generation = controller.schedule.generation;
        let first = wait(&controller, Duration::from_secs(12)).unwrap();
        assert!(first.telemetry.is_ok() && first.gpu.is_none());
        controller.configure(0, false);
        assert!(wait(&controller, Duration::from_millis(2200)).is_none());
        assert!(controller.samples.lock().unwrap().queue.is_empty());
        let start = Instant::now();
        controller.configure(2, false);
        let new_generation = controller.schedule.generation;
        let second = wait(&controller, Duration::from_secs(10)).unwrap();
        assert!(start.elapsed() >= Duration::from_secs(2));
        assert_ne!(generation, new_generation);
        assert!(second.telemetry.is_ok() && second.gpu.is_none());
    }

    #[test]
    fn paused_monitor_stays_asleep_and_rejects_late_samples() {
        let (commands, rx) = mpsc::channel();
        let samples = Arc::new(Mutex::new(Inbox::default()));
        let mut controller = Controller {
            commands,
            samples,
            schedule: Schedule::default(),
        };
        assert!(!controller.configure(0, true));
        assert!(controller.configure(2, true));
        let old = rx.try_recv().unwrap();
        assert!(!controller.configure(2, true));
        assert!(controller.configure(0, true));
        assert!(!rx.try_recv().unwrap().gpu);
        assert!(controller.configure(2, true));
        let resumed = rx.try_recv().unwrap();
        assert_ne!(old, resumed);
        let sample = |elapsed_seconds| TelemetryReading {
            frequency: None,
            sampled_at: SystemTime::now(),
            elapsed_seconds,
            telemetry: Err(String::new()),
            gpu: None,
            network: Err(String::new()),
        };
        let mut history = VecDeque::new();
        controller.collect(false, &mut history);
        {
            let mut inbox = controller.samples.lock().unwrap();
            assert!(!inbox.push(old.generation, sample(1.)));
            assert!(inbox.push(resumed.generation, sample(2.)));
            for n in 3..103 {
                assert!(!inbox.push(resumed.generation, sample(f64::from(n))));
            }
            assert_eq!(inbox.queue.len(), super::super::HISTORY_LIMIT);
        }
        controller.collect(true, &mut history);
        assert_eq!(history.len(), super::super::HISTORY_LIMIT);
        assert_eq!(history.front().unwrap().elapsed_seconds, 43.);
        assert_eq!(history.back().unwrap().elapsed_seconds, 102.);
        assert!(
            controller
                .samples
                .lock()
                .unwrap()
                .push(resumed.generation, sample(103.))
        );
        assert!(controller.configure(2, false));
        assert!(!rx.try_recv().unwrap().gpu);
        assert!(!controller.paused());
        drop(controller);
        assert!(rx.recv().is_err());
    }
}
