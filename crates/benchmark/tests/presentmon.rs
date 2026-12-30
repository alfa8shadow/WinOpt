use winopt_benchmark::{
    CaptureCoverage, FpsRecord, GpuBottleneck, TimingReport, TrialSeries,
    parse_presentmon_metrics_csv, parse_presentmon_metrics_json, parse_trial,
};

const MODERN: &str = "\u{feff}ProcessID,PresentRuntime,PresentMode,CPUStartTimeInMs,TimeInMs,MsBetweenPresents,MsBetweenDisplayChange,MsGPUTime,MsGPUBusy,MsGPUWait,MsCPUBusy,MsCPUWait,MsGPULatency,MsUntilDisplayed,MsAllInputToPhotonLatency,MsClickToPhotonLatency,MsRenderPresentLatency\r\n\
    42,DXGI,Hardware: Independent Flip,980,1000,10,16,9,3,6,4,5,7,2,12,NA,-0.5\r\n\
    42,DXGI,Hardware: Independent Flip,990,1010,10,NA,10,2,8,7,2,8,NA,N/A, ,1\r\n\
    42,DXGI,Hardware: Independent Flip,1010,1030,20,17,13,6,7,11,8,6,5,10,9,3\r\n";

#[test]
fn default_intel_columns_keep_present_clock_and_independent_distributions() {
    let rows = TrialSeries::default().parse(MODERN.as_bytes(), 42).unwrap();
    let frames: Vec<_> = rows.iter().map(|m| m.frame.clone()).collect();
    assert_eq!(frames[0].timestamp_seconds, 1.);
    assert_eq!(frames[2].timestamp_seconds, 1.03);
    let t = TimingReport::from_metrics(&rows);
    let summary = FpsRecord::from_timed_frames(&frames, &t).unwrap();
    assert!(summary.cpu_timing_metrics_available && summary.gpu_timing_metrics_available);
    assert_eq!((summary.average_fps, summary.median_fps), (75., 100.));
    assert_eq!(summary.one_percent_low_fps, 50.);
    assert_eq!(t.present_runtimes, ["DXGI"]);
    assert_eq!(t.present_modes, ["Hardware: Independent Flip"]);
    let intervals = t.between_display_change.unwrap();
    assert_eq!((intervals.count, intervals.p95_ms), (2, 17.));
    assert_eq!(t.gpu.unwrap().p50_ms, 10.);
    assert_eq!(t.gpu_busy.unwrap().p50_ms, 3.);
    assert_eq!(t.gpu_wait.unwrap().p50_ms, 7.);
    assert_eq!(t.gpu_latency.unwrap().p50_ms, 7.);
    assert_eq!(t.cpu_busy.unwrap().p50_ms, 7.);
    assert_eq!(t.cpu_wait.unwrap().p50_ms, 5.);
    assert_eq!(t.present_to_display.unwrap().count, 2);
    assert_eq!(t.present_to_render_complete.unwrap().count, 3);
    assert!(t.cpu_to_display.is_none());
    let click = t.click_to_photon.unwrap();
    assert_eq!((click.count, click.p50_ms), (1, 9.));
    let input = t.input_to_photon.unwrap();
    assert_eq!((input.count, input.p95_ms), (2, 12.));
}

#[test]
fn distinguish_gpu_wait_from_execution_and_check_millisecond_coverage() {
    let mut csv =
        String::from("ProcessID,TimeInMs,MsBetweenPresents,MsGPUTime,MsGPUBusy,MsGPUWait\n");
    for i in 0..200 {
        csv.push_str(&format!("42,{},10,10,3,7\n", i * 10));
    }
    let rows = parse_trial(csv.as_bytes(), Some(42)).unwrap();
    let t = TimingReport::from_metrics(&rows);
    assert_eq!(
        t.gpu_assessment.classification,
        GpuBottleneck::LikelyCpuOrSubmissionBound
    );
    assert_eq!(t.gpu_assessment.median_gpu_to_frame_ratio, Some(0.3));
    let frames: Vec<_> = rows.into_iter().map(|m| m.frame).collect();
    assert!(CaptureCoverage::assess(&frames, 2).unwrap().usable());
}

#[test]
fn cpu_only_clock_legacy_aliases_and_missing_values() {
    for (name, value) in [
        ("CPUStartTimeInMs", "1250"),
        ("CPUStartTimeInSeconds", "1.25"),
        ("CPUStartTime", "1250"),
    ] {
        let csv = format!(
            "{name},FrameTime,GPUBusy,GPUWait,CPUBusy,CPUWait,GPULatency,ClickToPhotonLatency,DisplayedTime\n{value},5,2,1,3,0,1,na,NA\n"
        );
        let row = &parse_presentmon_metrics_csv(csv.as_bytes()).unwrap()[0];
        assert_eq!(row.frame.timestamp_seconds, 1.25);
        assert!(row.frame.dropped);
        assert_eq!(row.cpu_wait_ms, Some(0.));
        assert_eq!(row.click_ms, None);
        assert_eq!(row.gpu_busy_ms, Some(2.));
    }
    let json = br#"[{"TimeInMs":500,"MsBetweenPresents":5,"MsClickToPhotonLatency":"N/A","MsAllInputToPhotonLatency":6,"MsGPUTime":4}]"#;
    let row = &parse_presentmon_metrics_json(&json[..]).unwrap()[0];
    assert_eq!(row.frame.timestamp_seconds, 0.5);
    assert_eq!(
        (row.input_ms, row.click_ms, row.gpu_time_ms),
        (Some(6.), None, Some(4.))
    );
}

#[test]
fn comparisons_fail_closed_for_ambiguous_clocks_or_changed_runtime() {
    let series = TrialSeries::default();
    series.parse(MODERN.as_bytes(), 42).unwrap();
    for invalid in [
        MODERN.replace("DXGI", "D3D9"),
        MODERN.replacen("DXGI", "D3D9", 1),
        MODERN.replacen("Independent Flip", "Copy", 1),
        MODERN.replace("TimeInMs", "TimeInQPC"),
        MODERN.replace(",1000,10,", ",1000,NA,"),
        MODERN.replace(",1000,10,", ",1000,0,"),
        MODERN.replace(",3,6,4,", ",NaN,6,4,"),
        MODERN.replace(",3,6,4,", ",3,-1,4,"),
        "ProcessID,TimeInMs,MsBetweenDisplayChange\n42,1000,10\n".into(),
    ] {
        assert!(series.parse(invalid.as_bytes(), 42).is_err());
    }
}
