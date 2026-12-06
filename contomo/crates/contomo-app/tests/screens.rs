//! 화면 시험(UI-01–UI-04). `egui_kittest`로 창 없이 화면을 그리고 위젯을 조작한다.

// 시험 파일이다. 시험 함수 밖의 도우미에서도 unwrap과 panic을 쓴다(PRD 7.3절의 예외).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;
use std::sync::Arc;

use contomo_app::engine::{Backend, Command, Event, LinkState, ScanSummary, TraceView, VolumeView};
use contomo_app::i18n::Lang;
use contomo_app::state::{Action, AppState, Density, FontSource, Settings, Tab};
use contomo_app::storage::DiskState;
use contomo_app::{fonts, ui};
use contomo_core::{
    Calibration, CalibrationRecord, Hertz, Meters, MetersPerSecond, ScanPlacement, Seconds,
};
use contomo_device::{
    AcquisitionLimits, AcquisitionParams, Device, LinkStats, SimDevice, SimProbe, SimScene,
};
use contomo_dsp::{
    DirectMute, FrameParams, VolumeThicknessParams, preprocess_frame, reconstruct_cpu,
    thickness_map,
};
use contomo_dsp::{
    PreprocessParams, Preprocessor, Reading, ScanReading, ThicknessParams, Unreadable, candidate,
};
use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;

const WIDTH: f32 = 1280.0;
const HEIGHT: f32 = 800.0;

fn harness(state: AppState) -> Harness<'static, AppState> {
    let (_, font) = fonts::load();
    let mut builder = Harness::builder().with_size([WIDTH, HEIGHT]);
    builder = match font {
        Some(bytes) => builder.with_context_setup(move |ctx| fonts::install(ctx, bytes)),
        // 한글 글꼴이 없는 장비(일부 CI 실행기)에서는 글자가 빈칸으로 나와도 시험은 돌린다
        None => builder.allow_missing_glyphs(),
    };
    builder.build_ui_state(|ui, state: &mut AppState| ui::draw(ui, state), state)
}

fn empty_state() -> AppState {
    AppState::new(Settings::default(), FontSource::Missing)
}

fn calibration() -> Calibration {
    Calibration::manual(MetersPerSecond::new(2757.0), Seconds::from_micros(29.2)).unwrap()
}

/// 송신 누설과 저면 에코 둘(442 µs, 855 µs)이 든 파형
fn trace(index: usize) -> Arc<TraceView> {
    let fs = Hertz::new(2.0e6);
    let raw: Vec<i16> = (0..4000)
        .map(|i| {
            let t = i as f64 / fs.value();
            let burst = |at: f64, amplitude: f64| {
                amplitude
                    * (-0.5 * ((t - at) * 45e3).powi(2)).exp()
                    * (std::f64::consts::TAU * 45e3 * (t - at)).cos()
            };
            (burst(30e-6, 20000.0) + burst(442e-6, 2500.0) + burst(855e-6, 600.0)).round() as i16
        })
        .collect();
    let mut pre = Preprocessor::new(
        raw.len(),
        fs,
        &PreprocessParams::around(Hertz::from_khz(50.0)),
    )
    .unwrap();
    let processed = pre.process(&raw).unwrap();
    Arc::new(TraceView {
        index,
        sample_rate: fs,
        filtered: processed.analytic().iter().map(|c| c.re).collect(),
        envelope: processed.envelope(),
        saturated: 0,
        raw,
    })
}

/// 스캔 다섯 개가 든 줄을 연 상태. 셋째 스캔은 판독 불가다.
fn loaded_state() -> AppState {
    let mut state = empty_state();
    let scans = (0..5)
        .map(|i| ScanSummary {
            label: format!("Pk266 Y041 Rot00 X{:04}", 100 + 10 * i),
            placement: Some(ScanPlacement {
                x: Meters::from_mm(100.0 + 10.0 * f64::from(i)),
                y: Meters::from_mm(400.0),
                rotation_deg: 0.0,
            }),
            note: String::new(),
        })
        .collect();
    state.apply(Event::Loaded {
        source: PathBuf::from("Pk266_Shear_X001-X201_Y041_Rot00.csv"),
        scans,
        half_spacing: Meters::ZERO,
    });
    state.apply(Event::Calibrated(CalibrationRecord::bare(calibration())));

    let view = trace(0);
    let found = candidate(
        &view.envelope,
        view.sample_rate,
        &calibration(),
        &ThicknessParams::default(),
    );
    let mut readings = vec![
        ScanReading {
            candidate: found,
            reading: Reading::Thickness(Meters::from_mm(569.2)),
        };
        5
    ];
    readings[2].reading = Reading::Unreadable(Unreadable::Ambiguous);
    state.apply(Event::Readings(readings));
    state.apply(Event::Trace(view));
    state.outbox.clear();
    state
}

#[test]
fn ui_01_five_tabs_switch() {
    let mut harness = harness(empty_state());
    harness.run();
    for (label, tab) in [
        ("실시간", Tab::Live),
        ("맵", Tab::Map),
        ("분석", Tab::Analysis),
        ("설정", Tab::Settings),
        ("파형", Tab::Waveform),
    ] {
        harness.get_by_label(label).click();
        harness.run();
        assert_eq!(harness.state().tab, tab, "{label}");
    }
    // 아직 만들지 않은 화면은 그 사실을 보여 준다
    harness.get_by_label("맵").click();
    harness.run();
    assert!(
        harness
            .query_by_label("맵 화면은 4단계에서 만든다.")
            .is_some()
    );
}

#[test]
fn ui_01_nothing_is_cut_off_at_1280_by_800() {
    for lang in [Lang::Ko, Lang::En] {
        let mut state = loaded_state();
        state.settings.lang = lang;
        // 수치 표시줄에서 가장 긴 글이 나오는 스캔
        state.selected = 2;
        let mut harness = harness(state);
        harness.run();

        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(WIDTH, HEIGHT));
        let tabs = match lang {
            Lang::Ko => ["실시간", "맵", "파형", "분석", "설정"],
            Lang::En => ["Live", "Map", "Waveform", "Analysis", "Settings"],
        };
        let readout = match lang {
            Lang::Ko => ["스캔", "위치", "두께", "커서", "진폭"],
            Lang::En => ["Scan", "Position", "Thickness", "Cursor", "Amplitude"],
        };
        for label in tabs.into_iter().chain(readout) {
            let rect = harness.get_by_label(label).rect();
            assert!(screen.contains_rect(rect), "{lang:?} {label}: {rect:?}");
        }
        // 조정 패널의 단추는 오른쪽 끝을 넘지 않는다. 세로로는 스크롤된다.
        let buttons: Vec<_> = harness.get_all_by_label("+").collect();
        assert!(buttons.len() >= 8, "{}", buttons.len());
        for button in buttons {
            let rect = button.rect();
            assert!(
                rect.right() <= WIDTH && rect.left() >= 0.0,
                "{lang:?}: {rect:?}"
            );
        }
        // 현장용 밀도에서 누르는 대상의 높이는 44 px 이상이다(NFR-09)
        assert!(harness.get_by_label(tabs[4]).rect().height() >= 44.0);
    }
}

#[test]
fn ui_02_gate_peaks_and_their_difference_are_shown() {
    let mut state = loaded_state();
    // 게이트 1은 송신 누설(30 µs), 게이트 2는 첫 저면 에코(442 µs)를 잡는다
    state.gates[1].start = Seconds::from_micros(400.0);
    state.refresh_gates();
    let first = state.gates[0].peak.unwrap().time.as_micros();
    let second = state.gates[1].peak.unwrap().time.as_micros();
    assert!((first - 30.0).abs() < 2.0, "{first}");
    assert!((second - 442.0).abs() < 2.0, "{second}");

    let mut harness = harness(state);
    harness.run();
    for value in [first, second, second - first] {
        let text = format!("{value:.1} µs");
        assert!(harness.query_by_label(&text).is_some(), "{text}");
    }
}

#[test]
fn ui_03_language_and_density_apply_without_restart() {
    let mut harness = harness(empty_state());
    harness.run();
    harness.get_by_label("설정").click();
    harness.run();
    let tall = harness.get_by_label("설정").rect().height();
    assert!(tall >= 44.0, "{tall}");

    harness.get_by_label("English").click();
    harness.run();
    assert_eq!(harness.state().settings.lang, Lang::En);
    assert!(harness.query_by_label("Waveform").is_some());
    assert!(harness.query_by_label("파형").is_none());
    assert!(harness.query_by_label("Display density").is_some());

    harness.get_by_label("Office (compact)").click();
    harness.run();
    assert_eq!(harness.state().settings.density, Density::Office);
    let short = harness.get_by_label("Settings").rect().height();
    assert!((24.0..44.0).contains(&short), "{short}");

    harness.get_by_label("inch").click();
    harness.run();
    harness.get_by_label("한국어").click();
    harness.run();
    assert!(harness.query_by_label("파형").is_some());
    assert!(harness.query_by_label("화면 밀도").is_some());
}

#[test]
fn ui_03_length_unit_changes_the_readout() {
    let mut state = loaded_state();
    state.tab = Tab::Waveform;
    let mut harness = harness(state);
    harness.run();
    assert!(harness.query_by_label("569.2 mm").is_some());

    harness.state_mut().settings.length_unit = contomo_app::state::LengthUnit::Inch;
    harness.run();
    assert!(harness.query_by_label("22.41 in").is_some());
    assert!(harness.query_by_label("569.2 mm").is_none());
}

#[test]
fn prc_04_unreadable_scan_shows_the_reason_instead_of_a_number() {
    let mut state = loaded_state();
    state.selected = 2;
    let mut harness = harness(state);
    harness.run();
    assert!(
        harness
            .query_by_label("판독 불가 (비슷한 에코가 또 있음)")
            .is_some()
    );
    assert!(harness.query_by_label("569.2 mm").is_none());
}

#[test]
fn ui_04_korean_note_can_be_typed() {
    let mut harness = harness(loaded_state());
    harness.run();
    let note = harness.get_by_role(egui::accesskit::Role::MultilineTextInput);
    note.scroll_to_me();
    harness.run();
    let note = harness.get_by_role(egui::accesskit::Role::MultilineTextInput);
    note.focus();
    harness.run();
    harness
        .get_by_role(egui::accesskit::Role::MultilineTextInput)
        .type_text("측정 위치 3번");
    harness.run();

    assert_eq!(harness.state().note, "측정 위치 3번");
    assert_eq!(harness.state().note.chars().count(), 8);
    assert!(harness.state().outbox.iter().any(|action| matches!(
        action,
        Action::Engine(Command::SetNote(0, text)) if text == "측정 위치 3번"
    )));
}

#[test]
fn dev_02_play_pause_and_restart_buttons_send_commands() {
    let mut harness = harness(loaded_state());
    harness.run();
    harness.get_by_label("처음부터").click();
    harness.run();
    // "재생"은 구획 제목과 단추에 함께 쓰인다. 단추를 고른다.
    harness
        .get_by_role_and_label(egui::accesskit::Role::Button, "재생")
        .click();
    harness.run();
    assert_eq!(
        harness.state().outbox,
        [
            Action::Engine(Command::Restart),
            Action::Engine(Command::Play)
        ]
    );

    // 재생 중이면 같은 자리에 "일시 정지"가 나온다
    harness.state_mut().apply(Event::Playback {
        playing: true,
        position: 1,
        finished: false,
    });
    harness.run();
    harness.get_by_label("일시 정지").click();
    harness.run();
    assert_eq!(
        harness.state().outbox.last(),
        Some(&Action::Engine(Command::Pause))
    );
}

/// 행렬 어레이 시뮬레이터로 볼륨 하나를 받은 상태
fn live_state() -> AppState {
    let mut state = empty_state();
    let scene = SimScene::default();
    let truth = Calibration::manual(scene.velocity, scene.zero_time).unwrap();
    let mut device = SimDevice::new(SimProbe::Matrix4x8, scene);
    let geometry = device.info().geometry.clone();
    let raw = device.synthesize().unwrap();
    let params = FrameParams {
        band: PreprocessParams::around(Hertz::from_khz(50.0)),
        direct_mute: Some(DirectMute {
            velocity: truth.velocity(),
            zero_time: truth.zero_time(),
            tail: Seconds::from_micros(50.0),
            taper: Seconds::from_micros(20.0),
        }),
    };
    let frame = preprocess_frame(&raw, &geometry, &params).unwrap();
    let grid = contomo_core::VolumeGrid::covering(
        Meters::from_mm(400.0),
        Meters::from_mm(200.0),
        Meters::from_mm(1000.0),
        Meters::from_mm(10.0),
    )
    .unwrap();
    let volume = reconstruct_cpu(&frame, &geometry, &truth, &grid).unwrap();
    let map = thickness_map(&volume, &VolumeThicknessParams::default());

    state.apply(Event::Simulating {
        probe: SimProbe::Matrix4x8,
        model: "시뮬레이터(행렬 32소자)".to_owned(),
        n_pairs: 496,
        limits: AcquisitionLimits::default(),
        acquisition: AcquisitionParams::default(),
    });
    state.apply(Event::Calibrated(CalibrationRecord::bare(truth)));
    state.apply(Event::Volume(Arc::new(VolumeView {
        seq: 0,
        volume,
        map,
        calibration: truth,
        on_gpu: false,
        preprocess_ms: 30.0,
        recon_ms: 40.0,
    })));
    state.outbox.clear();
    state
}

#[test]
fn ui_05_live_tab_shows_three_slices_and_the_thickness_under_the_cursor() {
    let state = live_state();
    assert_eq!(
        state.tab,
        Tab::Live,
        "어레이 장치를 고르면 실시간 화면으로 간다"
    );
    // 커서는 영역의 가운데, 저면 깊이에서 시작한다
    let at = state.cursor_position().unwrap();
    assert!((at.z.as_mm() - 300.0).abs() <= 10.0, "{}", at.z.as_mm());
    let reading = state.live_reading().unwrap().thickness().unwrap().as_mm();
    assert!((reading - 300.0).abs() <= 10.0, "{reading}");

    let mut harness = harness(state);
    harness.run();
    for title in ["B-스캔 · X–Z", "C-스캔 · X–Y", "D-스캔 · Y–Z"] {
        let rect = harness.get_by_label(title).rect();
        assert!(
            rect.right() <= WIDTH && rect.bottom() <= HEIGHT,
            "{title}: {rect:?}"
        );
    }
    // 수치 표시줄에 커서 좌표와 두께가 나온다
    let unit = contomo_app::state::LengthUnit::Millimeter;
    let position = format!(
        "X {} · Y {} · Z {}",
        unit.format(at.x),
        unit.format(at.y),
        unit.format(at.z)
    );
    assert!(harness.query_by_label(&position).is_some(), "{position}");
}

#[test]
fn ui_05_moving_the_cursor_in_one_view_updates_the_others_in_the_same_frame() {
    let mut harness = harness(live_state());
    harness.run();
    let before = harness.state().live.cursor;
    let version = harness.state().live.version;

    // B-스캔(X–Z) 안의 한 점을 누른다. 제목 바로 아래가 플롯이다.
    let title = harness.get_by_label("B-스캔 · X–Z").rect();
    let point = egui::pos2(title.left() + 90.0, title.bottom() + 260.0);
    harness.hover_at(point);
    harness.drag_at(point);
    harness.drop_at(point);
    // 한 프레임만 돌린다
    harness.step();

    let after = harness.state().live.cursor;
    assert_ne!(after, before, "커서가 옮겨지지 않았다");
    // B-스캔에서는 X와 깊이가 바뀌고 Y는 그대로다
    assert_eq!(after[1], before[1]);
    assert!(after[0] != before[0] || after[2] != before[2]);
    // 다른 단면의 그림이 다시 만들어졌다
    assert!(harness.state().live.version > version);
    // 같은 프레임의 수치 표시줄이 새 좌표를 보여 준다
    let at = harness.state().cursor_position().unwrap();
    let unit = contomo_app::state::LengthUnit::Millimeter;
    let position = format!(
        "X {} · Y {} · Z {}",
        unit.format(at.x),
        unit.format(at.y),
        unit.format(at.z)
    );
    assert!(harness.query_by_label(&position).is_some(), "{position}");
}

#[test]
fn ui_06_adjust_panel_has_all_thirteen_items_within_the_screen() {
    let mut harness = harness(live_state());
    harness.run();
    // 설계 문서 7.2절의 항목. 음속은 "음속 자동"과 값 칸으로 이루어진다.
    for label in [
        "동작 주파수",
        "송신 반주기 수",
        "아날로그 이득",
        "TGC 기울기",
        "TGC 지연",
        "평균 횟수",
        "깊이 범위",
        "음속 자동",
        "필터 대역폭",
        "표면파 억제",
        "복셀 크기",
        "디지털 이득",
        "색상표",
        "표시 범위",
        "영상 평활화",
    ] {
        let found: Vec<_> = harness.get_all_by_label(label).collect();
        assert!(!found.is_empty(), "{label}");
        for node in found {
            assert!(node.rect().right() <= WIDTH, "{label}: {:?}", node.rect());
        }
    }
    harness.get_by_label("측정 시작").click();
    harness.run();
    assert_eq!(harness.state().outbox, [Action::Engine(Command::Play)]);
}

#[test]
fn ui_06_values_stay_inside_the_range_the_device_accepts() {
    let mut state = live_state();
    // 장치가 이득을 20–60 dB만 받는다
    state.limits = AcquisitionLimits {
        gain_db: (20.0, 60.0),
        ..AcquisitionLimits::default()
    };
    state.acquisition.gain_db = 75.0;
    state.acquisition.averages = 500;
    state.commit_acquisition();
    assert_eq!(state.acquisition.gain_db, 60.0);
    assert_eq!(state.acquisition.averages, 64);
    assert_eq!(
        state.outbox,
        [Action::Engine(Command::SetAcquisition(state.acquisition))]
    );

    // 표시 조건은 정해진 범위로 자르고, 명령 없이 그림만 다시 만든다
    state.outbox.clear();
    let version = state.live.version;
    state.display.digital_gain_db = 99.0;
    state.display.range_db = 5.0;
    state.commit_display();
    assert_eq!(
        (state.display.digital_gain_db, state.display.range_db),
        (60.0, 10.0)
    );
    assert!(state.live.version > version);
    assert!(state.outbox.is_empty());

    // 저장한 데이터를 열면 실시간이 아니다. 수집 조건은 읽기만 한다.
    assert!(state.is_live());
    assert!(!loaded_state().is_live());
}

#[test]
fn cal_03_and_prc_06_warnings_show_in_the_status_bar() {
    let mut state = live_state();
    state.apply(Event::CalibrationWarning(Some("잔차 4.0 µs".to_owned())));
    state.apply(Event::Backend(Backend::Cpu));
    let mut harness = harness(state);
    harness.run();
    assert!(
        harness
            .query_by_label("자동 교정이 값을 내지 못해 앞의 값을 쓴다: 잔차 4.0 µs")
            .is_some()
    );
    assert!(
        harness
            .query_by_label("GPU를 쓸 수 없어 CPU로 격자를 줄여 계산한다")
            .is_some()
    );
    // 경고가 풀리면 사라진다
    harness.state_mut().apply(Event::CalibrationWarning(None));
    harness.run();
    assert!(
        harness
            .query_by_label_contains("자동 교정이 값을 내지 못해")
            .is_none()
    );
}

#[test]
fn dev_01_settings_offer_the_three_simulator_kinds() {
    let mut state = empty_state();
    state.tab = Tab::Settings;
    let mut harness = harness(state);
    harness.run();
    harness.get_by_label("시뮬레이터: 행렬 32소자").click();
    harness.run();
    harness.get_by_label("시뮬레이터: 탐촉자 한 쌍").click();
    harness.run();
    assert_eq!(
        harness.state().outbox,
        [
            Action::Engine(Command::UseSimulator(SimProbe::Matrix4x8)),
            Action::Engine(Command::UseSimulator(SimProbe::SinglePair)),
        ]
    );
    assert!(harness.query_by_label("시뮬레이터: 선형 12소자").is_some());
}

/// 파형 화면과 설정 화면을 그림으로 저장한다. 사람이 눈으로 확인하는 용도다.
///
/// ```text
/// cargo test -p contomo-app --test screens -- --ignored
/// ```
#[test]
#[ignore = "GPU가 필요하고 그림을 비교하지 않는다. 화면을 눈으로 볼 때 돌린다"]
fn render_screens_to_png() {
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/screens");
    std::fs::create_dir_all(&out).unwrap();
    for (name, tab, lang) in [
        ("waveform-ko", Tab::Waveform, Lang::Ko),
        ("waveform-en", Tab::Waveform, Lang::En),
        ("settings-ko", Tab::Settings, Lang::Ko),
    ] {
        let mut state = loaded_state();
        state.tab = tab;
        state.settings.lang = lang;
        state.gates[1].start = Seconds::from_micros(400.0);
        state.refresh_gates();
        let (font, bytes) = fonts::load();
        state.font = font;
        let mut harness = Harness::builder()
            .with_size([WIDTH, HEIGHT])
            .wgpu()
            .with_context_setup(move |ctx| {
                if let Some(bytes) = bytes {
                    fonts::install(ctx, bytes);
                }
            })
            .build_ui_state(|ui, state: &mut AppState| ui::draw(ui, state), state);
        harness.run();
        let image = harness.render().unwrap();
        let path = out.join(format!("{name}.png"));
        image.save(&path).unwrap();
        eprintln!("{}", path.display());
    }

    {
        let mut state = live_state();
        let (font, bytes) = fonts::load();
        state.font = font;
        let mut harness = Harness::builder()
            .with_size([WIDTH, HEIGHT])
            .wgpu()
            .with_context_setup(move |ctx| {
                if let Some(bytes) = bytes {
                    fonts::install(ctx, bytes);
                }
            })
            .build_ui_state(|ui, state: &mut AppState| ui::draw(ui, state), state);
        harness.run();
        let path = out.join("live-ko.png");
        harness.render().unwrap().save(&path).unwrap();
        eprintln!("{}", path.display());
    }

    // 공개 데이터가 내려받아져 있으면 실제 처리 스레드로 한 줄을 열어 그린다
    let csv = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../data/bam-pk266/Pk266_Shear_X001-X201_Y041_Rot00.csv");
    if !csv.exists() {
        eprintln!("건너뜀: {}가 없다", csv.display());
        return;
    }
    let engine = contomo_app::engine::spawn(|| {}).unwrap();
    let (font, bytes) = fonts::load();
    let mut state = AppState::new(Settings::default(), font);
    let wait = std::time::Duration::from_secs(30);
    let pump = |state: &mut AppState, until: &dyn Fn(&Event) -> bool| loop {
        let event = engine.events.recv_timeout(wait).unwrap();
        let done = until(&event);
        state.apply(event);
        if done {
            break;
        }
    };
    engine.commands.send(Command::Open(csv)).unwrap();
    pump(&mut state, &|e| matches!(e, Event::Playback { .. }));
    // 계단 1(X = 120 mm)과 계단 4(X = 1,880 mm)의 평탄부로 두 두께 교정을 한다
    engine
        .commands
        .send(Command::CalibrateTwoThickness([
            (5, Meters::from_mm(569.9)),
            (181, Meters::from_mm(210.3)),
        ]))
        .unwrap();
    pump(&mut state, &|e| matches!(e, Event::Readings(_)));
    engine.commands.send(Command::Select(60)).unwrap();
    pump(&mut state, &|e| matches!(e, Event::Playback { .. }));
    state.gates[1].start = Seconds::from_micros(300.0);
    state.refresh_gates();
    eprintln!(
        "교정: {:.1} m/s, {:.2} µs · 스캔 61: {:?}",
        state.calibration.velocity().value(),
        state.calibration.zero_time().as_micros(),
        state.reading()
    );

    let mut harness = Harness::builder()
        .with_size([WIDTH, HEIGHT])
        .wgpu()
        .with_context_setup(move |ctx| {
            if let Some(bytes) = bytes {
                fonts::install(ctx, bytes);
            }
        })
        .build_ui_state(|ui, state: &mut AppState| ui::draw(ui, state), state);
    harness.run();
    let path = out.join("waveform-pk266.png");
    harness.render().unwrap().save(&path).unwrap();
    eprintln!("{}", path.display());
}

#[test]
fn ui_05_start_stop_and_save_take_three_actions() {
    let mut harness = harness(live_state());
    harness.run();
    let playback = |playing| Event::Playback {
        playing,
        position: 0,
        finished: false,
    };
    harness.get_by_label("측정 시작").click();
    harness.run();
    harness.state_mut().apply(playback(true));
    harness.run();
    harness.get_by_label("측정 정지").click();
    harness.run();
    harness.state_mut().apply(playback(false));
    harness.run();
    // 현장용 밀도에서 누르는 대상의 높이는 44 px 이상이다(NFR-09)
    let save = harness.get_by_label("저장");
    assert!(save.rect().height() >= 44.0, "{:?}", save.rect());
    save.click();
    harness.run();
    assert_eq!(
        harness.state().outbox,
        [
            Action::Engine(Command::Play),
            Action::Engine(Command::Pause),
            Action::Engine(Command::SaveFrame)
        ]
    );

    // 저장한 수가 상태줄에 나온다
    harness.state_mut().apply(Event::Stored { scans: 1 });
    harness.run();
    assert!(harness.query_by_label("저장한 스캔 1").is_some());

    // 받는 프레임을 모두 저장하게 한다
    harness.state_mut().outbox.clear();
    harness.get_by_label("받는 프레임 모두 저장").click();
    harness.run();
    assert_eq!(
        harness.state().outbox,
        [Action::Engine(Command::Record(true))]
    );
}

#[test]
fn dev_06_link_trouble_and_low_storage_show_in_the_status_bar() {
    let shown = |event: Event, text: &str| {
        let mut harness = harness(live_state());
        harness.state_mut().apply(event);
        harness.run();
        let node = harness.get_by_label(text);
        assert!(node.rect().right() <= WIDTH, "{text}: {:?}", node.rect());
    };
    shown(
        Event::Link(LinkState::Lost("끊김".to_owned())),
        "연결이 끊겨 다시 연결하는 중이다",
    );
    shown(
        Event::Link(LinkState::Restored { attempt: 2 }),
        "다시 연결했다. 시도 횟수 2",
    );
    shown(
        Event::Link(LinkState::GaveUp("끊김".to_owned())),
        "세 번 다시 연결했으나 실패했다. 장치와 케이블을 확인한 뒤 측정을 다시 시작한다",
    );
    shown(
        Event::LinkStats(LinkStats {
            dropped_frames: 2,
            rejected_messages: 1,
            reconnects: 1,
        }),
        "프레임 누락 2 · 버린 패킷 1",
    );
    shown(
        Event::Disk(DiskState::Low),
        "저장 공간이 500 MB 아래다. 공간을 비운다",
    );
    shown(
        Event::Disk(DiskState::Full),
        "저장 공간이 100 MB 아래여서 저장을 막았다. 공간을 비운다",
    );
}

#[test]
fn dev_04_settings_connect_to_a_tcp_device() {
    let mut state = empty_state();
    state.tab = Tab::Settings;
    state.address_input = " 192.168.0.20:7340 ".to_owned();
    let mut harness = harness(state);
    harness.run();
    assert!(harness.query_by_label("TCP 장치").is_some());
    harness.get_by_label("연결").click();
    harness.run();
    assert_eq!(
        harness.state().outbox,
        [Action::Engine(Command::Connect(
            "192.168.0.20:7340".to_owned()
        ))]
    );

    // 연결되면 어레이 장치는 실시간 화면으로 간다
    harness.state_mut().apply(Event::Connected {
        address: "192.168.0.20:7340".to_owned(),
        model: "ConTomo Sim M32".to_owned(),
        n_pairs: 496,
        limits: AcquisitionLimits::default(),
        acquisition: AcquisitionParams::default(),
    });
    harness.run();
    assert_eq!(harness.state().tab, Tab::Live);
    assert!(harness.state().is_live());
    assert!(harness.query_by_label("ConTomo Sim M32").is_some());

    // 저장하지 않고 남은 측정을 옮겨 둔 곳을 설정 화면에서 알린다
    harness.state_mut().apply(Event::Recovered {
        path: PathBuf::from("recovered").join("a.contomo"),
        scans: 3,
        incomplete: 0,
    });
    harness.state_mut().tab = Tab::Settings;
    harness.run();
    assert!(
        harness
            .query_by_label_contains("저장하지 않은 측정을 파일로 옮겨 두었다")
            .is_some()
    );
}
