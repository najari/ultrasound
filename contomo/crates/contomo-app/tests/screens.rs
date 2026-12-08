//! 화면 시험(UI-01–UI-04). `egui_kittest`로 창 없이 화면을 그리고 위젯을 조작한다.

// 시험 파일이다. 시험 함수 밖의 도우미에서도 unwrap과 panic을 쓴다(PRD 7.3절의 예외).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;
use std::sync::Arc;

use contomo_app::engine::{
    Backend, Command, Compound, Event, LinkState, MapSpec, MapView, ScanSummary, TraceView,
    VolumeView,
};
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
    // 격자를 만들기 전의 맵 화면은 할 일을 알려 준다
    harness.get_by_label("맵").click();
    harness.run();
    assert!(
        harness
            .query_all_by_label("장치를 연결하고 격자를 만들면 칸마다 잴 수 있다")
            .next()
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

    // 설정 화면은 길어서 스크롤한다. 누를 단추가 보이게 한 뒤 누른다.
    harness.get_by_label("English").scroll_to_me();
    harness.run();
    harness.get_by_label("English").click();
    harness.run();
    assert_eq!(harness.state().settings.lang, Lang::En);
    assert!(harness.query_by_label("Waveform").is_some());
    assert!(harness.query_by_label("파형").is_none());
    assert!(harness.query_by_label("Display density").is_some());

    harness.get_by_label("Office (compact)").scroll_to_me();
    harness.run();
    harness.get_by_label("Office (compact)").click();
    harness.run();
    assert_eq!(harness.state().settings.density, Density::Office);
    let short = harness.get_by_label("Settings").rect().height();
    assert!((24.0..44.0).contains(&short), "{short}");

    harness.get_by_label("inch").scroll_to_me();
    harness.run();
    harness.get_by_label("inch").click();
    harness.run();
    harness.get_by_label("한국어").scroll_to_me();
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
    state.apply(Event::CalibrationWarning(Some(
        contomo_core::Message::same("잔차 4.0 µs"),
    )));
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

    // 맵 화면: 실제 처리 스레드로 시뮬레이터의 5 × 3칸 격자를 재서 그린다
    {
        let engine = contomo_app::engine::spawn(|| {}).unwrap();
        let (font, bytes) = fonts::load();
        let mut state = AppState::new(Settings::default(), font);
        let wait = std::time::Duration::from_secs(60);
        let send = |command: Command| engine.commands.send(command).unwrap();
        send(Command::UseSimulator(SimProbe::Matrix4x8));
        send(Command::DefineMap(MapSpec::default()));
        for cell in 1..=15usize {
            send(Command::MapMeasure);
            loop {
                let event = engine.events.recv_timeout(wait).unwrap();
                let done = matches!(&event, Event::Map(view) if view.map.measured() == cell);
                // 작업 폴더를 정하지 않아 저장은 되지 않는다. 그 오류는 그림에 넣지 않는다.
                if !matches!(event, Event::Failed(_)) {
                    state.apply(event);
                }
                if done {
                    break;
                }
            }
        }
        send(Command::MapSelect { col: 1, row: 1 });
        while let Ok(event) = engine
            .events
            .recv_timeout(std::time::Duration::from_millis(500))
        {
            if !matches!(event, Event::Failed(_)) {
                state.apply(event);
            }
        }
        state.tab = Tab::Map;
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
        let path = out.join("map-ko.png");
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
        Event::Link(LinkState::Lost(contomo_core::Message::same("끊김"))),
        "연결이 끊겨 다시 연결하는 중이다",
    );
    shown(
        Event::Link(LinkState::Restored { attempt: 2 }),
        "다시 연결했다. 시도 횟수 2",
    );
    shown(
        Event::Link(LinkState::GaveUp(contomo_core::Message::same("끊김"))),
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
    assert!(harness.query_by_label("TCP·직렬 장치").is_some());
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

/// 3 × 2칸 격자의 맵 상태. `measured`칸을 쟀고 합성 볼륨이 있다.
fn map_view(measured: usize, current: (u32, u32)) -> MapView {
    use contomo_core::{Position, ScanMap, Volume, VolumeGrid};
    let mm = Meters::from_mm;
    let mut map = ScanMap::new("맵", (mm(0.0), mm(0.0)), (mm(100.0), mm(100.0)), 3, 2).unwrap();
    let mut at = Some((0, 0));
    for index in 0..measured {
        let (col, row) = at.unwrap();
        map.set_cell(col, row, Some(index)).unwrap();
        at = map.next_in_path(col, row);
    }
    // 600 × 300 × 500 mm, 저면 300 mm. 오른쪽 끝의 열들은 아무것도 없어 판독 불가다.
    let grid = VolumeGrid::new(
        60,
        30,
        50,
        mm(10.0),
        Position {
            x: mm(-195.0),
            y: mm(-95.0),
            z: mm(5.0),
        },
    )
    .unwrap();
    let mut data = vec![0.001f32; grid.voxel_count()];
    for iy in 0..30 {
        for ix in 0..50 {
            data[grid.index(ix, iy, 30)] = 1.0;
        }
    }
    let volume = Volume::new(grid, data).unwrap();
    let thickness = thickness_map(&volume, &VolumeThicknessParams::default());
    MapView {
        map,
        current,
        volume: (measured > 0).then(|| Arc::new(volume)),
        thickness: (measured > 0).then(|| Arc::new(thickness)),
        coverage: Arc::new(vec![1; 60 * 30]),
        compound: Compound::Mean,
        version: measured as u64,
        editable: true,
    }
}

fn map_state() -> AppState {
    let mut state = live_state();
    state.tab = Tab::Map;
    state.outbox.clear();
    state
}

#[test]
fn ui_08_a_grid_is_defined_then_measured_cell_by_cell() {
    let mut harness = harness(map_state());
    harness.run();
    // 격자를 정한다. 값은 정해진 범위 안에서만 바뀐다.
    for label in ["열 수", "행 수", "X 간격", "Y 간격"] {
        assert!(
            harness.query_all_by_label(label).next().is_some(),
            "{label}"
        );
    }
    harness.get_by_label("격자 만들기").click();
    harness.run();
    assert_eq!(
        harness.state().outbox,
        [Action::Engine(Command::DefineMap(MapSpec::default()))]
    );

    // 엔진이 빈 격자를 알린다. 첫 칸부터 잰다.
    harness.state_mut().outbox.clear();
    harness
        .state_mut()
        .apply(Event::Map(Arc::new(map_view(0, (0, 0)))));
    harness.run();
    assert!(harness.query_all_by_label("열 1 · 행 1").next().is_some());
    assert!(harness.query_all_by_label("0 / 6").next().is_some());
    let measure = harness.get_by_label("이 칸 측정");
    assert!(measure.rect().height() >= 44.0);
    measure.click();
    harness.run();
    assert_eq!(
        harness.state().outbox,
        [Action::Engine(Command::MapMeasure)]
    );

    // 두 칸을 잰 뒤: 셋째 칸(열 3)에 와 있다. 두께 지도와 단면이 보인다.
    harness.state_mut().outbox.clear();
    harness
        .state_mut()
        .apply(Event::Map(Arc::new(map_view(2, (2, 0)))));
    harness.run();
    assert!(harness.query_all_by_label("열 3 · 행 1").next().is_some());
    assert!(harness.query_all_by_label("2 / 6").next().is_some());
    assert!(harness.query_by_label("격자와 두께 지도").is_some());
    assert!(harness.query_by_label("지금 칸의 단면 · X–Z").is_some());
    assert!(
        harness
            .query_by_label_contains("빗금은 판독 불가")
            .is_some()
    );
    assert!(harness.state().map.thickness.is_some());
    assert!(harness.state().map.section.is_some());

    // 재는 순서대로 앞뒤 칸으로 간다. 행이 바뀌면 방향이 바뀐다.
    harness.get_by_label("이전 칸").click();
    harness.run();
    harness.get_by_label("다음 칸").click();
    harness.run();
    assert_eq!(
        harness.state().outbox,
        [
            Action::Engine(Command::MapSelect { col: 1, row: 0 }),
            Action::Engine(Command::MapSelect { col: 2, row: 1 })
        ]
    );
    // 화살표로도 칸을 옮긴다. 격자 밖으로는 나가지 않는다.
    harness.state_mut().outbox.clear();
    harness.key_press(egui::Key::ArrowUp);
    harness.run();
    harness.key_press(egui::Key::ArrowRight);
    harness.run();
    assert_eq!(
        harness.state().outbox,
        [Action::Engine(Command::MapSelect { col: 2, row: 1 })]
    );
}

#[test]
fn ui_08_a_cell_is_deleted_and_the_recompounding_can_be_cancelled() {
    let mut harness = harness(map_state());
    // 잰 칸(열 2)에 와 있다
    harness
        .state_mut()
        .apply(Event::Map(Arc::new(map_view(3, (1, 0)))));
    harness.run();
    harness.get_by_label("칸 삭제").click();
    harness.run();
    assert_eq!(
        harness.state().outbox,
        [Action::Engine(Command::MapDelete { col: 1, row: 0 })]
    );

    // 다시 합성하는 동안 진행률이 나오고 그만둘 수 있다
    harness.state_mut().outbox.clear();
    harness.state_mut().apply(Event::MapProgress(Some((1, 2))));
    harness.run();
    assert!(harness.query_by_label("다시 합성하는 중 1 / 2").is_some());
    harness.get_by_label("그만두기").click();
    harness.run();
    assert_eq!(
        harness.state().outbox,
        [Action::Engine(Command::CancelRebuild)]
    );
    harness.state_mut().apply(Event::MapProgress(None));
    harness.run();
    assert!(harness.query_by_label("그만두기").is_none());

    // 저장한 프로젝트의 맵은 볼 수만 있다
    let mut stored = map_view(3, (1, 0));
    stored.editable = false;
    harness.state_mut().outbox.clear();
    harness.state_mut().apply(Event::Map(Arc::new(stored)));
    harness.run();
    assert!(
        harness
            .query_by_label("저장한 프로젝트의 맵이다. 볼 수만 있다")
            .is_some()
    );
    harness.get_by_label("칸 삭제").click();
    harness.get_by_label("이 칸 측정").click();
    harness.run();
    assert!(harness.state().outbox.is_empty());
}

#[test]
fn ui_10_holding_a_step_button_keeps_changing_the_value() {
    let mut harness = harness(map_state());
    harness.run();
    assert_eq!(harness.state().map.spec.cols, 5);
    // 맵 화면의 첫 "+"는 "열 수"의 것이다. 누른 채로 2초 남짓 둔다. 0.5초 뒤부터 0.1초마다
    // 값이 바뀐다.
    let plus = harness
        .get_all_by_label("+")
        .next()
        .unwrap()
        .rect()
        .center();
    harness.drag_at(plus);
    for _ in 0..150 {
        harness.step();
    }
    harness.drop_at(plus);
    harness.run();
    let cols = harness.state().map.spec.cols;
    assert!(cols >= 9, "한 번 눌러 {cols}열이 됐다");
    // 한 번 눌렀다 떼면 하나만 바뀐다
    harness.get_all_by_label("+").next().unwrap().click();
    harness.run();
    assert_eq!(harness.state().map.spec.cols, cols + 1);
}

#[test]
fn ui_07_the_3d_view_rotates_zooms_pans_and_snaps_to_presets() {
    use contomo_render::view3d::DisplayMode;
    let mut harness = harness(live_state());
    harness.run();
    let area = harness.get_by_label("3D 뷰").rect();
    assert!(area.width() > 200.0 && area.height() > 200.0, "{area:?}");
    // 볼륨에 카메라를 맞춰 두었다. 그릴 크기를 화면이 정했다.
    let fitted = harness.state().view3d.camera;
    assert!(harness.state().view3d.bounds.is_some());
    let wanted = harness.state().view3d.wanted;
    assert!(wanted[0] >= 200 && wanted[1] >= 200, "{wanted:?}");
    assert!(!harness.state().view3d.interacting);

    // 끌면 돈다. 오른쪽으로 끌면 yaw가 줄고 아래로 끌면 pitch가 는다.
    let center = area.center();
    harness.drag_at(center);
    harness.step();
    harness.hover_at(center + egui::vec2(60.0, 0.0));
    harness.step();
    let turned = harness.state().view3d.camera;
    assert!(turned.yaw_rad < fitted.yaw_rad, "{turned:?}");
    assert!((turned.pitch_rad - fitted.pitch_rad).abs() < 1e-4);
    assert_eq!(turned.distance_m, fitted.distance_m);
    // 끄는 동안에는 절반 해상도로 그리게 한다
    assert!(harness.state().view3d.interacting);
    harness.hover_at(center + egui::vec2(60.0, 40.0));
    harness.step();
    assert!(harness.state().view3d.camera.pitch_rad > turned.pitch_rad);
    harness.drop_at(center + egui::vec2(60.0, 40.0));
    harness.run();
    assert!(!harness.state().view3d.interacting);

    // 휠을 굴리면 다가간다
    let before = harness.state().view3d.camera;
    harness.hover_at(center);
    harness.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, 200.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: egui::Modifiers::NONE,
    });
    harness.run();
    let nearer = harness.state().view3d.camera;
    assert!(nearer.distance_m < before.distance_m, "{nearer:?}");
    assert_eq!(nearer.yaw_rad, before.yaw_rad);

    // 오른쪽 단추로 끌면 옮겨진다. 방향은 그대로다.
    harness.event(egui::Event::PointerButton {
        pos: center,
        button: egui::PointerButton::Secondary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    harness.step();
    harness.hover_at(center + egui::vec2(50.0, 30.0));
    harness.step();
    harness.event(egui::Event::PointerButton {
        pos: center + egui::vec2(50.0, 30.0),
        button: egui::PointerButton::Secondary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    harness.run();
    let moved = harness.state().view3d.camera;
    assert_ne!(moved.target_m, nearer.target_m);
    assert_eq!(
        (moved.yaw_rad, moved.pitch_rad),
        (nearer.yaw_rad, nearer.pitch_rad)
    );

    // 방향 단추. 정면은 B-스캔과, 평면은 C-스캔과 같은 방향이다.
    harness.get_by_label("정면").click();
    harness.run();
    let front = harness.state().view3d.camera;
    assert_eq!((front.yaw_rad, front.pitch_rad), (0.0, 0.0));
    harness.get_by_label("평면").click();
    harness.run();
    let top = harness.state().view3d.camera;
    assert!((top.pitch_rad - std::f32::consts::FRAC_PI_2).abs() < 1e-6);
    for label in ["측면", "등각"] {
        harness.get_by_label(label).click();
        harness.run();
    }
    // 초기화하면 처음 맞춘 카메라로 돌아간다
    harness.get_by_label("초기화").click();
    harness.run();
    assert_eq!(harness.state().view3d.camera, fitted);

    // 표시 방식에 따라 쓰는 값만 조정 패널에 나온다
    assert!(harness.query_by_label("표시 방식").is_some());
    assert!(harness.query_by_label("절단면").is_some());
    assert!(harness.query_by_label("임계값").is_none());
    harness.state_mut().view3d.mode = DisplayMode::Isosurface;
    harness.run();
    assert!(harness.query_all_by_label("임계값").next().is_some());
    harness.state_mut().view3d.mode = DisplayMode::Composite;
    harness.run();
    assert!(harness.query_all_by_label("불투명도").next().is_some());
    assert!(harness.query_by_label("임계값").is_none());
}

#[test]
fn ui_10_two_fingers_zoom_and_move_the_3d_view() {
    let mut harness = harness(live_state());
    harness.run();
    let center = harness.get_by_label("3D 뷰").rect().center();
    let before = harness.state().view3d.camera;
    let touch = |id: u64, phase: egui::TouchPhase, pos: egui::Pos2| egui::Event::Touch {
        device_id: egui::TouchDeviceId(1),
        id: egui::TouchId(id),
        phase,
        pos,
        force: None,
    };
    // 두 손가락을 대고 벌린다. 가운데는 그대로 둔다.
    harness.hover_at(center);
    let (left, right) = (egui::vec2(-30.0, 0.0), egui::vec2(30.0, 0.0));
    harness.event(touch(1, egui::TouchPhase::Start, center + left));
    harness.event(touch(2, egui::TouchPhase::Start, center + right));
    harness.step();
    for spread in [1.5f32, 2.0, 2.5] {
        harness.event(touch(1, egui::TouchPhase::Move, center + left * spread));
        harness.event(touch(2, egui::TouchPhase::Move, center + right * spread));
        harness.step();
    }
    let zoomed = harness.state().view3d.camera;
    assert!(zoomed.distance_m < 0.6 * before.distance_m, "{zoomed:?}");
    // 벌리는 동안에는 돌지 않는다
    assert_eq!(
        (zoomed.yaw_rad, zoomed.pitch_rad),
        (before.yaw_rad, before.pitch_rad)
    );
    assert!(harness.state().view3d.interacting);

    // 두 손가락을 같이 끌면 옮겨진다
    let shift = egui::vec2(40.0, 25.0);
    harness.event(touch(
        1,
        egui::TouchPhase::Move,
        center + left * 2.5 + shift,
    ));
    harness.event(touch(
        2,
        egui::TouchPhase::Move,
        center + right * 2.5 + shift,
    ));
    harness.step();
    let panned = harness.state().view3d.camera;
    assert_ne!(panned.target_m, zoomed.target_m);
    assert!((panned.distance_m - zoomed.distance_m).abs() < 0.05 * zoomed.distance_m);

    harness.event(touch(1, egui::TouchPhase::End, center + left * 2.5 + shift));
    harness.event(touch(
        2,
        egui::TouchPhase::End,
        center + right * 2.5 + shift,
    ));
    harness.run();
    assert!(!harness.state().view3d.interacting);
}

/// 분석 화면. 시뮬레이터의 볼륨 하나를 본다.
fn analysis_state() -> AppState {
    let mut state = live_state();
    state.tab = Tab::Analysis;
    state.outbox.clear();
    state
}

/// B-스캔(X–Z) 안의 한 점을 누른다. 제목 바로 아래가 플롯이다.
fn click_in_b(harness: &mut Harness<'static, AppState>, dx: f32, dy: f32) {
    let title = harness.get_by_label("B-스캔 · X–Z").rect();
    let point = egui::pos2(title.left() + dx, title.bottom() + dy);
    // 누름과 뗌을 다른 프레임에 넣는다. 한 프레임에 넣으면 누른 것으로 치지 않는다.
    harness.hover_at(point);
    harness.step();
    harness.drag_at(point);
    harness.step();
    harness.drop_at(point);
    harness.run();
}

fn added(state: &AppState) -> Vec<contomo_core::Annotation> {
    state
        .outbox
        .iter()
        .filter_map(|action| match action {
            Action::Engine(Command::AddAnnotation(note)) => Some((**note).clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn ui_09_reading_tools_place_annotations_on_the_slices() {
    use contomo_app::state::Tool;
    use contomo_core::{AnnotationKind, AnnotationShape, AnnotationTarget};
    let mut harness = harness(analysis_state());
    harness.run();
    for label in ["판독 도구", "주석", "보고서", "자동 교정"] {
        assert!(
            harness.query_all_by_label(label).next().is_some(),
            "{label}"
        );
    }
    assert!(
        harness
            .query_by_label("주석이 없다. 판독 도구를 고르고 단면을 누른다")
            .is_some()
    );

    // 커서 도구로 누르면 커서만 옮겨진다
    let before = harness.state().analysis.cursor;
    click_in_b(&mut harness, 90.0, 260.0);
    assert_ne!(harness.state().analysis.cursor, before);
    assert!(added(harness.state()).is_empty());

    // 점 도구: 한 번 누르면 주석 하나. 둘레의 가장 큰 값에 맞춘다.
    harness.get_by_label("점").click();
    harness.run();
    assert_eq!(harness.state().analysis.tool, Tool::Point);
    // 점 반사체(X 60 mm, 깊이 150 mm) 가까이를 누른다
    let grid = *harness.state().live.volume.as_ref().unwrap().volume.grid();
    click_in_b(&mut harness, 90.0, 260.0);
    let notes = added(harness.state());
    assert_eq!(notes.len(), 1);
    let AnnotationShape::Point(at) = &notes[0].shape else {
        panic!("점이 아니다: {:?}", notes[0].shape);
    };
    // 복셀 중심에 맞춰져 있다
    let voxel = grid.nearest(*at);
    assert_eq!(grid.position(voxel[0], voxel[1], voxel[2]), *at);
    assert_eq!(notes[0].target, AnnotationTarget::Scan(0));
    assert_eq!(notes[0].kind, AnnotationKind::Other);
    assert_eq!(notes[0].placed_with, harness.state().calibration);

    // 엔진이 주석 목록을 돌려주면 목록과 수치 표시줄에 나온다
    harness.state_mut().outbox.clear();
    harness.state_mut().apply(Event::Annotations(notes.clone()));
    harness.run();
    assert!(harness.query_by_label_contains("#1 기타 · X").is_some());

    // 거리 도구: 두 번 눌러야 주석이 된다
    harness.get_by_label("거리").click();
    harness.run();
    click_in_b(&mut harness, 100.0, 200.0);
    assert!(added(harness.state()).is_empty());
    assert_eq!(harness.state().analysis.pending.len(), 1);
    assert!(harness.query_by_label("찍은 점").is_some());
    click_in_b(&mut harness, 160.0, 320.0);
    let notes2 = added(harness.state());
    assert_eq!(notes2.len(), 1);
    assert!(matches!(notes2[0].shape, AnnotationShape::Distance(..)));
    assert!(notes2[0].shape.length().unwrap().as_mm() > 10.0);
    assert!(harness.state().analysis.pending.is_empty());

    // 상자 도구도 두 번
    harness.state_mut().outbox.clear();
    harness.get_by_label("상자").click();
    harness.run();
    click_in_b(&mut harness, 100.0, 200.0);
    click_in_b(&mut harness, 160.0, 320.0);
    assert!(matches!(
        added(harness.state())[0].shape,
        AnnotationShape::Box { .. }
    ));

    // 곡선 도구: 점을 모으다가 끝내기를 눌러야 주석이 된다. 도구를 바꾸면 모으던 점은 버린다.
    harness.state_mut().outbox.clear();
    harness.get_by_label("곡선").click();
    harness.run();
    for (dx, dy) in [(100.0, 200.0), (140.0, 240.0), (180.0, 220.0)] {
        click_in_b(&mut harness, dx, dy);
    }
    assert!(added(harness.state()).is_empty());
    assert_eq!(harness.state().analysis.pending.len(), 3);
    harness.get_by_label("곡선 끝내기").click();
    harness.run();
    let curve = added(harness.state());
    assert!(matches!(&curve[0].shape, AnnotationShape::Curve(points) if points.len() == 3));
    click_in_b(&mut harness, 100.0, 200.0);
    harness.get_by_label("커서").click();
    harness.run();
    assert!(harness.state().analysis.pending.is_empty());
}

#[test]
fn ui_09_annotations_are_listed_edited_and_flagged_after_recalibration() {
    use contomo_core::{Annotation, AnnotationKind, AnnotationShape, AnnotationTarget, Position};
    let mut harness = harness(analysis_state());
    let calibration = harness.state().calibration;
    let note = |kind, x_mm: f64, target| Annotation {
        kind,
        shape: AnnotationShape::Point(Position {
            x: Meters::from_mm(x_mm),
            y: Meters::from_mm(2.5),
            z: Meters::from_mm(152.5),
        }),
        note: "피복 150".to_owned(),
        target,
        placed_with: calibration,
    };
    harness.state_mut().apply(Event::Annotations(vec![
        note(AnnotationKind::Rebar, 62.5, AnnotationTarget::Scan(0)),
        // 다른 스캔에 붙은 주석은 이 화면에 나오지 않는다
        note(AnnotationKind::Duct, -80.0, AnnotationTarget::Scan(3)),
    ]));
    harness.run();
    assert!(
        harness
            .query_by_label_contains("#1 철근 · X 62.5 mm")
            .is_some()
    );
    assert!(harness.query_by_label_contains("#2 덕트").is_none());
    assert!(
        harness
            .query_by_label("교정이 바뀌어 깊이가 달라졌다")
            .is_none()
    );

    // 목록에서 고르면 커서가 그 주석으로 가고, 종류와 메모를 고칠 수 있다
    harness.get_by_label_contains("#1 철근").click();
    harness.run();
    assert_eq!(harness.state().analysis.selected, Some(0));
    assert_eq!(harness.state().analysis.note, "피복 150");
    let at = harness.state().analysis_cursor().unwrap();
    assert!((at.x.as_mm() - 62.5).abs() < 2.6 && (at.z.as_mm() - 152.5).abs() < 2.6);
    assert!(harness.query_all_by_label("주석 메모").next().is_some());
    harness.get_by_label("주석 지우기").click();
    harness.run();
    assert_eq!(
        harness.state().outbox.last(),
        Some(&Action::Engine(Command::DeleteAnnotation(0)))
    );

    // 음속을 다시 교정하면 그 주석에 표시가 붙고 깊이가 달라진다
    let faster = Calibration::manual(
        MetersPerSecond::new(calibration.velocity().value() * 1.1),
        calibration.zero_time(),
    )
    .unwrap();
    harness.state_mut().calibration = faster;
    harness.run();
    assert!(
        harness
            .query_by_label("교정이 바뀌어 깊이가 달라졌다")
            .is_some()
    );
    assert!(harness.query_by_label_contains("깊이 167.").is_some());
}

#[test]
fn rpt_01_a_captured_view_carries_its_conditions_and_cursor() {
    use contomo_app::state::Figure;
    let mut harness = harness(analysis_state());
    harness.run();
    harness.get_by_label("B 담기").click();
    harness.run();
    let Some(Action::Capture(request)) = harness.state().outbox.last().cloned() else {
        panic!("그림을 담으라는 청이 없다");
    };
    // 뷰가 그려진 자리와 그 순간의 조건이 들어 있다
    assert!(request.rect.width() > 100.0 && request.rect.height() > 300.0);
    assert!(request.title.contains("B-스캔"));
    let names: Vec<&str> = request
        .conditions
        .iter()
        .map(|(name, _)| name.as_str())
        .collect();
    for name in [
        "데이터",
        "음속",
        "영점 시간",
        "교정 방법",
        "필터 대역폭",
        "복셀 크기",
        "표시 범위",
        "커서",
        "진폭",
    ] {
        assert!(names.contains(&name), "{name}: {names:?}");
    }
    let velocity = &request
        .conditions
        .iter()
        .find(|(n, _)| n == "음속")
        .unwrap()
        .1;
    assert!(velocity.ends_with("m/s"), "{velocity}");
    let cursor = &request
        .conditions
        .iter()
        .find(|(n, _)| n == "커서")
        .unwrap()
        .1;
    assert!(
        cursor.starts_with("X ") && cursor.contains("깊이"),
        "{cursor}"
    );

    // 앱은 창의 화면에서 그 자리를 오려 그림으로 만든다
    let mut screen = egui::ColorImage::filled([1280, 800], egui::Color32::BLACK);
    let inside = (
        request.rect.center().x as usize,
        request.rect.center().y as usize,
    );
    screen[inside] = egui::Color32::from_rgb(200, 100, 50);
    let figure = Figure::from_screen(&screen, 1.0, (*request).clone()).unwrap();
    assert_eq!(figure.image.width, request.rect.width().round() as usize);
    assert_eq!(figure.image.height, request.rect.height().round() as usize);
    assert_eq!(
        figure.image.rgba.len(),
        figure.image.width * figure.image.height * 4
    );
    let (fx, fy) = (
        inside.0 - request.rect.min.x.round() as usize,
        inside.1 - request.rect.min.y.round() as usize,
    );
    let at = (fy * figure.image.width + fx) * 4;
    assert_eq!(&figure.image.rgba[at..at + 4], &[200, 100, 50, 255]);
    assert_eq!(figure.conditions, request.conditions);
    // 화면 밖의 자리는 그림이 되지 않는다
    let mut outside = (*request).clone();
    outside.rect = egui::Rect::from_min_size(egui::pos2(5000.0, 5000.0), egui::vec2(10.0, 10.0));
    assert!(Figure::from_screen(&screen, 1.0, outside).is_none());

    // 담은 그림의 순서를 바꾸고 지운다
    let mut second = figure.clone();
    second.title = "둘째 그림".to_owned();
    harness.state_mut().figures = vec![figure, second];
    harness.state_mut().outbox.clear();
    harness.run();
    assert!(harness.query_all_by_label("2").next().is_some());
    harness.get_all_by_label("아래로").next().unwrap().click();
    harness.run();
    assert_eq!(harness.state().figures[0].title, "둘째 그림");
    harness
        .get_all_by_label("그림 지우기")
        .next()
        .unwrap()
        .click();
    harness.run();
    assert_eq!(harness.state().figures.len(), 1);
    assert!(harness.state().figures[0].title.contains("B-스캔"));
}

#[test]
fn dev_07_a_weak_element_shows_in_the_array_diagram_and_the_status_bar() {
    use contomo_app::engine::ElementStatus;
    use contomo_dsp::ElementLevels;
    let mut harness = harness(live_state());
    harness.run();
    // 상태를 받기 전에는 구획이 없다
    assert!(harness.query_by_label("장치 상태").is_none());

    // 4 × 8 배열에서 소자 6번(번호 5)이 약하다
    let positions = (0..32)
        .map(|i| {
            (
                Meters::from_mm(30.0 * f64::from(i % 8) - 105.0),
                Meters::from_mm(30.0 * f64::from(i / 8) - 45.0),
            )
        })
        .collect();
    let mut level_db = vec![0.0f32; 32];
    level_db[5] = -31.0;
    let weak = level_db.iter().map(|&v| v < -12.0).collect();
    let status = ElementStatus {
        positions,
        levels: ElementLevels { level_db, weak },
    };
    harness
        .state_mut()
        .apply(Event::Elements(Arc::new(status.clone())));
    harness
        .state_mut()
        .apply(Event::Health(contomo_device::Health {
            battery_percent: Some(87.0),
            temperature_c: Some(31.0),
        }));
    harness.run();
    assert!(harness.query_by_label("장치 상태").is_some());
    assert!(harness.query_by_label("87 %").is_some());
    assert!(harness.query_by_label("31 °C").is_some());
    // 배열 그림이 조정 패널 안에 있다
    let diagram = harness.get_by_label("배열 그림").rect();
    assert!(
        diagram.width() > 100.0 && diagram.right() <= WIDTH,
        "{diagram:?}"
    );
    // 약한 소자의 번호(1부터)가 조정 패널과 상태줄에 나온다
    let warning = "신호가 약한 소자: 6. 그 소자의 접촉을 확인한다";
    assert_eq!(harness.query_all_by_label(warning).count(), 2);

    // 고른 배열에서는 경고가 없다
    let mut even = status;
    even.levels.level_db[5] = 0.0;
    even.levels.weak[5] = false;
    harness.state_mut().apply(Event::Elements(Arc::new(even)));
    harness.run();
    assert!(harness.query_by_label(warning).is_none());
    assert!(harness.query_by_label("소자들의 신호가 고르다").is_some());
}

/// PDF에서 뽑은 글에서 빈칸과 줄바꿈을 지운다. 줄이 바뀐 자리와 상관없이 찾기 위해서다.
fn squeeze(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

#[test]
fn rpt_02_the_report_carries_project_calibrations_annotations_figures_and_thickness() {
    use contomo_app::engine::ProjectDetails;
    use contomo_app::state::Figure;
    use contomo_core::{
        Annotation, AnnotationKind, AnnotationShape, AnnotationTarget, CalibrationMethod, Position,
        ProjectInfo,
    };
    let mut state = analysis_state();
    let calibration = state.calibration;
    // 저장한 프로젝트를 연 것처럼 정보와 교정 기록을 준다. 교정 둘, 스캔 셋.
    let surface = Calibration::new(
        calibration.velocity(),
        calibration.zero_time(),
        CalibrationMethod::SurfaceWave {
            residual: Seconds::from_micros(0.12),
            pairs_used: 294,
        },
    )
    .unwrap();
    state.apply(Event::Details(Arc::new(ProjectDetails {
        info: ProjectInfo {
            name: "교각 3".to_owned(),
            structure: "○○교 3번 교각 북면".to_owned(),
            inspector: "검사자 갑".to_owned(),
            note: "우천 뒤 이틀".to_owned(),
        },
        calibrations: vec![
            CalibrationRecord {
                calibration: surface,
                placement: None,
                recorded_at_unix_s: Some(1_796_651_100),
            },
            CalibrationRecord::bare(Calibration::nominal()),
        ],
        scans: vec![
            ("측정 0001".to_owned(), Some(0)),
            ("측정 0002".to_owned(), Some(0)),
            ("측정 0003".to_owned(), Some(1)),
        ],
        device: None,
    })));
    assert_eq!(state.info_input.name, "교각 3");
    let point = Position {
        x: Meters::from_mm(62.5),
        y: Meters::from_mm(2.5),
        z: Meters::from_mm(152.5),
    };
    state.apply(Event::Annotations(vec![
        Annotation {
            kind: AnnotationKind::Rebar,
            shape: AnnotationShape::Point(point),
            note: "피복 150 mm".to_owned(),
            target: AnnotationTarget::Scan(0),
            placed_with: calibration,
        },
        Annotation {
            kind: AnnotationKind::Duct,
            shape: AnnotationShape::Distance(
                point,
                Position {
                    x: Meters::from_mm(92.5),
                    ..point
                },
            ),
            note: String::new(),
            target: AnnotationTarget::Scan(2),
            placed_with: calibration,
        },
    ]));
    state.figures.push(Figure {
        title: "B-스캔 · 측정 0001".to_owned(),
        description: "철근 아래 공극 의심".to_owned(),
        conditions: vec![("음속".to_owned(), "2700 m/s".to_owned())],
        image: contomo_app::slices::SliceImage {
            width: 40,
            height: 30,
            rgba: [200, 120, 40, 255].repeat(40 * 30),
        },
    });

    let report = ui::document(&state, Lang::Ko, 1_796_651_100);
    assert!(report.title.contains("교각 3"));
    let info: Vec<(&str, &str)> = report
        .info
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    for wanted in [
        ("구조물", "○○교 3번 교각 북면"),
        ("검사자", "검사자 갑"),
        ("작성일", "2026-12-07"),
        ("비고", "우천 뒤 이틀"),
    ] {
        assert!(info.contains(&wanted), "{wanted:?}: {info:?}");
    }
    assert!(
        info.iter()
            .any(|(name, value)| *name == "프로그램" && value.starts_with("ConTomo "))
    );

    // 교정 기록: 방법과 잔차, 시각, 그 교정을 쓰는 스캔
    let calibrations = &report.tables[0];
    assert_eq!(calibrations.title, "교정 기록");
    assert_eq!(calibrations.rows.len(), 2);
    let first = calibrations.rows[0].join(" | ");
    assert!(first.contains("자동(표면파) · 잔차 0.12 µs"), "{first}");
    assert!(first.contains("2026-12-07 13:45 UTC"), "{first}");
    assert!(first.ends_with("측정 0001, 측정 0002"), "{first}");
    assert!(calibrations.rows[1].join(" | ").ends_with("측정 0003"));

    // 주석 표: 보고 있는 스캔의 주석은 진폭까지, 다른 스캔의 주석은 모양에서 구한 값
    let notes = &report.tables[1];
    assert_eq!(notes.rows.len(), 2);
    let rebar = notes.rows[0].join(" | ");
    assert!(
        rebar.contains("철근") && rebar.contains("측정 0001"),
        "{rebar}"
    );
    assert!(
        rebar.contains("dB") && rebar.contains("피복 150 mm"),
        "{rebar}"
    );
    let duct = notes.rows[1].join(" | ");
    assert!(
        duct.contains("덕트") && duct.contains("측정 0003") && duct.contains("길이 30.0 mm"),
        "{duct}"
    );

    // 담은 그림 다음에 두께 지도가 온다
    assert_eq!(report.figures.len(), 2);
    assert_eq!(report.figures[0].title, "B-스캔 · 측정 0001");
    assert_eq!(report.figures[1].title, "두께 지도");
    let thickness = &report.figures[1];
    assert_eq!(
        thickness.rgba.len(),
        (thickness.width * thickness.height * 4) as usize
    );
    assert!(
        thickness
            .conditions
            .iter()
            .any(|(name, _)| name == "중앙 두께")
    );

    // PDF로 쓰고 다시 읽어 한글이 글로 남았는지 본다. 한글 글꼴이 없는 장비에서는 건너뛴다.
    if contomo_app::fonts::load().1.is_none() {
        eprintln!("건너뜀: 한글 글꼴이 없다");
        return;
    }
    let dir = std::env::temp_dir().join(format!("contomo-report-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("교각 3.pdf");
    let (written, warning) = contomo_app::export::write_report(&report, &path).unwrap();
    assert_eq!(written, path);
    assert_eq!(warning, None);
    let doc = lopdf::Document::load(&path).unwrap();
    let pages: Vec<u32> = doc.get_pages().keys().copied().collect();
    assert!(pages.len() >= 2, "{} 쪽", pages.len());
    let text = squeeze(&doc.extract_text(&pages).unwrap());
    for wanted in [
        "콘크리트초음파검사보고서",
        "○○교3번교각북면",
        "교정기록",
        "자동(표면파)",
        "피복150mm",
        "철근아래공극의심",
        "두께지도",
    ] {
        assert!(text.contains(wanted), "{wanted}");
    }
    eprintln!(
        "보고서 {} 쪽, {} 바이트",
        pages.len(),
        std::fs::metadata(&path).unwrap().len()
    );
    if let Some(keep) = std::env::var_os("CONTOMO_KEEP_REPORT") {
        std::fs::copy(&path, keep).unwrap();
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn ui_12_all_waveforms_fill_one_screen_in_the_array_layout() {
    use contomo_dsp::{Gather, GatherTrace};
    let mut state = live_state();
    state.tab = Tab::Waveform;
    let mut harness = harness(state);
    harness.run();
    // 모아 보기를 켜면 엔진에 송신 소자를 알린다
    harness.get_by_label("모아 보기").scroll_to_me();
    harness.run();
    harness.get_by_label("모아 보기").click();
    harness.run();
    assert!(harness.state().gather.on);
    assert!(
        harness
            .state()
            .outbox
            .iter()
            .any(|action| matches!(action, Action::Engine(Command::SetGather(Some(0)))))
    );
    assert!(
        harness
            .query_by_label_contains("어레이 데이터에서만")
            .is_some()
    );

    // 4 × 8 배열. 송신 소자 3번(번호 2)
    let traces = (0..32u16)
        .map(|i| GatherTrace {
            element: i,
            x: Meters::from_mm(30.0 * f64::from(i % 8) - 105.0),
            y: Meters::from_mm(30.0 * f64::from(i / 8) - 45.0),
            samples: (i != 2).then(|| {
                (0..240)
                    .map(|k| (f64::from(k) * 0.3 + f64::from(i)).sin() as f32)
                    .collect()
            }),
        })
        .collect();
    harness.state_mut().apply(Event::Gather(Arc::new(Gather {
        tx: 2,
        duration: Seconds::from_micros(2048.0),
        traces,
        peak: 1.0,
    })));
    harness.run();
    let area = harness.get_by_label("모아 보기: 파형 31").rect();
    // 가운데 영역을 거의 다 쓴다
    assert!(area.width() > 800.0 && area.height() > 500.0, "{area:?}");
    assert!(
        harness
            .query_by_label("송신 소자 3 · 파형 31 · 2048 µs")
            .is_some()
    );
}

/// 메모리에 두는 eframe 저장소. 프로그램을 다시 실행하는 것을 흉내 낸다.
#[derive(Default)]
struct MemoryStorage(std::collections::HashMap<String, String>);

impl eframe::Storage for MemoryStorage {
    fn get_string(&self, key: &str) -> Option<String> {
        self.0.get(key).cloned()
    }

    fn set_string(&mut self, key: &str, value: String) {
        self.0.insert(key.to_owned(), value);
    }

    fn remove_string(&mut self, key: &str) {
        self.0.remove(key);
    }

    fn flush(&mut self) {}
}

#[test]
fn ui_11_the_chosen_layout_moves_the_views_and_survives_a_restart() {
    use contomo_app::state::ViewLayout;
    // 표준 배치: 3D 뷰는 오른쪽 아래, B-스캔은 왼쪽 끝
    let mut harness = harness(live_state());
    harness.run();
    let b_standard = harness.get_by_label("B-스캔 · X–Z").rect();
    let v3d_standard = harness.get_by_label("3D 뷰").rect();
    assert!(v3d_standard.left() > b_standard.right(), "{v3d_standard:?}");

    // 설정 화면에서 "3D 크게"를 고른다
    harness.state_mut().tab = Tab::Settings;
    harness.run();
    harness.get_by_label("3D 크게").scroll_to_me();
    harness.run();
    harness.get_by_label("3D 크게").click();
    harness.run();
    assert_eq!(harness.state().settings.layout, ViewLayout::Large3d);

    // 실시간 화면: 3D 뷰가 왼쪽에 크게, 오른쪽 위에 B와 D, 그 아래에 C
    harness.state_mut().tab = Tab::Live;
    harness.run();
    harness.run();
    let v3d = harness.get_by_label("3D 뷰").rect();
    let b = harness.get_by_label("B-스캔 · X–Z").rect();
    let c = harness.get_by_label("C-스캔 · X–Y").rect();
    assert!(
        v3d.area() > 2.0 * v3d_standard.area(),
        "{v3d:?} / {v3d_standard:?}"
    );
    let d = harness.get_by_label("D-스캔 · Y–Z").rect();
    assert!(
        b.left() > v3d.right() && d.left() > b.right(),
        "{b:?} {d:?}"
    );
    assert!(c.top() > b.bottom() && c.left() > v3d.right(), "{c:?}");

    // 단면만: 3D 뷰가 없고 3D를 그리지 않는다
    harness.state_mut().settings.layout = ViewLayout::SlicesOnly;
    harness.state_mut().views = contomo_app::ui::tiles::preset(ViewLayout::SlicesOnly);
    harness.run();
    harness.run();
    assert!(harness.query_by_label("3D 뷰").is_none());
    assert_eq!(harness.state().view3d.wanted, [0, 0]);

    // 저장했다가 다시 읽으면(다시 실행) 같은 배치다. 배치가 없던 판의 설정은 표준이다.
    let mut storage = MemoryStorage::default();
    eframe::set_value(&mut storage, "settings", &harness.state().settings);
    let reopened: Settings = eframe::get_value(&storage, "settings").unwrap();
    assert_eq!(reopened.layout, ViewLayout::SlicesOnly);
    let saved = storage.0["settings"].clone();
    let old = saved.replace(",layout:SlicesOnly", "");
    assert_ne!(old, saved, "{saved}");
    eframe::Storage::set_string(&mut storage, "settings", old);
    let older: Settings = eframe::get_value(&storage, "settings").unwrap();
    assert_eq!(older.layout, ViewLayout::Standard);
    assert_eq!(older.lang, reopened.lang);
}

#[test]
fn design_7_3_shortcuts_start_save_choose_a_view_and_move_the_cursor() {
    use contomo_app::state::ViewFocus;
    let mut harness = harness(live_state());
    harness.run();
    // 단추를 눌러 단추에 초점이 있어도 Space는 한 번만 듣는다
    harness.get_by_label("측정 시작").click();
    harness.run();
    harness.state_mut().outbox.clear();
    harness.key_press(egui::Key::Space);
    harness.run();
    assert_eq!(harness.state().outbox, [Action::Engine(Command::Play)]);
    harness.state_mut().apply(Event::Playback {
        playing: true,
        position: 0,
        finished: false,
    });
    harness.state_mut().outbox.clear();
    harness.key_press(egui::Key::Space);
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::S);
    harness.run();
    assert_eq!(
        harness.state().outbox,
        [
            Action::Engine(Command::Pause),
            Action::Engine(Command::SaveFrame)
        ]
    );

    // 3: D(Y–깊이) 단면. 오른쪽은 +Y, 위는 얕은 쪽이다.
    let start = harness.state().live.cursor;
    harness.key_press(egui::Key::Num3);
    harness.run();
    assert_eq!(harness.state().focus, ViewFocus::D);
    harness.key_press(egui::Key::ArrowRight);
    harness.run();
    harness.key_press(egui::Key::ArrowUp);
    harness.run();
    let moved = harness.state().live.cursor;
    assert_eq!(moved, [start[0], start[1] + 1, start[2] - 1]);
    // 1: B(X–깊이) 단면
    harness.key_press(egui::Key::Num1);
    harness.run();
    harness.key_press(egui::Key::ArrowLeft);
    harness.run();
    assert_eq!(
        harness.state().live.cursor,
        [moved[0] - 1, moved[1], moved[2]]
    );
    // 4: 3D 뷰는 화살표로 돈다
    let yaw = harness.state().view3d.camera.yaw_rad;
    harness.key_press(egui::Key::Num4);
    harness.run();
    harness.key_press(egui::Key::ArrowRight);
    harness.run();
    assert_eq!(harness.state().focus, ViewFocus::View3d);
    assert!(harness.state().view3d.camera.yaw_rad != yaw);
    // 단면을 누르면 그 단면이 키를 받는다. 왼쪽의 축 눈금 칸을 피해 플롯 안을 누른다.
    let title = harness.get_by_label("C-스캔 · X–Y").rect();
    let point = egui::pos2(title.center().x + 100.0, title.bottom() + 100.0);
    harness.hover_at(point);
    harness.step();
    harness.drag_at(point);
    harness.step();
    harness.drop_at(point);
    harness.run();
    assert_eq!(harness.state().focus, ViewFocus::C);

    // 분석 화면에서도 화살표로 커서가 움직인다. 파형 화면에서는 숫자 키가 뷰를 고르지 않는다.
    harness.state_mut().tab = Tab::Analysis;
    harness.run();
    harness.run();
    let before = harness.state().analysis.cursor;
    harness.key_press(egui::Key::ArrowUp);
    harness.run();
    assert_eq!(
        harness.state().analysis.cursor,
        [before[0], before[1] + 1, before[2]]
    );
    harness.state_mut().tab = Tab::Waveform;
    harness.run();
    harness.key_press(egui::Key::Num2);
    harness.run();
    assert_eq!(harness.state().focus, ViewFocus::C);
}
#[test]
fn nfr_11_errors_follow_the_chosen_language() {
    let mut state = empty_state();
    state.settings.lang = Lang::En;
    state.apply(Event::Failed(contomo_core::Message::new(
        "저장할 프로젝트가 없다",
        "There is no project to save",
    )));
    let mut harness = harness(state);
    harness.run();
    assert!(
        harness
            .query_by_label_contains("There is no project to save")
            .is_some()
    );
    assert!(
        harness
            .query_by_label_contains("저장할 프로젝트가 없다")
            .is_none()
    );
    harness.state_mut().settings.lang = Lang::Ko;
    harness.run();
    assert!(
        harness
            .query_by_label_contains("저장할 프로젝트가 없다")
            .is_some()
    );

    // 엔진이 내는 오류도 두 언어다: 열 수 없는 파일
    let engine = contomo_app::engine::spawn(|| {}).unwrap();
    engine
        .commands
        .send(Command::Open(PathBuf::from("note.txt")))
        .unwrap();
    let failed = std::iter::from_fn(|| {
        engine
            .events
            .recv_timeout(std::time::Duration::from_secs(10))
            .ok()
    })
    .find_map(|event| match event {
        Event::Failed(reason) => Some(reason),
        _ => None,
    })
    .unwrap();
    assert!(!contomo_core::has_hangul(&failed.en), "{failed:?}");
    assert!(contomo_core::has_hangul(&failed.ko), "{failed:?}");
}

#[test]
fn ui_11_a_view_is_dragged_into_another_and_the_arrangement_is_kept() {
    use contomo_app::state::{ViewFocus, ViewLayout};
    use contomo_app::ui::tiles;
    let mut harness = harness(live_state());
    harness.run();
    // 3D 뷰의 탭을 B 단면의 탭 줄로 끌어 놓으면 B와 3D가 탭으로 묶인다
    // 탭은 뷰의 제목보다 위에 있다
    let tab = |harness: &Harness<'static, contomo_app::state::AppState>, label: &str| {
        harness
            .query_all_by_label(label)
            .map(|node| node.rect())
            .min_by(|a, b| a.top().total_cmp(&b.top()))
            .unwrap()
    };
    let from = tab(&harness, "3D").center();
    let to = tab(&harness, "B").right_center() + egui::vec2(40.0, 0.0);
    harness.hover_at(from);
    harness.step();
    harness.drag_at(from);
    harness.step();
    for step in 1..=10 {
        let t = step as f32 / 10.0;
        harness.hover_at(from + (to - from) * t);
        harness.step();
    }
    harness.drop_at(to);
    harness.run();
    harness.run();
    let pane_parent = |state: &contomo_app::state::AppState, focus| {
        let id = state.views.tiles.find_pane(&focus).unwrap();
        state.views.tiles.parent_of(id).unwrap()
    };
    let state = harness.state();
    assert_eq!(
        pane_parent(state, ViewFocus::View3d),
        pane_parent(state, ViewFocus::B),
        "3D 뷰가 B와 같은 탭 묶음에 들어가지 않았다"
    );
    assert!(tiles::is_complete(&state.views, ViewLayout::Standard));

    // 저장했다가 다시 읽어도 같은 배치다
    let mut storage = MemoryStorage::default();
    eframe::set_value(&mut storage, "views", &state.views);
    let reopened: tiles::ViewTree = eframe::get_value(&storage, "views").unwrap();
    assert!(tiles::is_complete(&reopened, ViewLayout::Standard));
    assert_eq!(
        reopened
            .tiles
            .find_pane(&ViewFocus::View3d)
            .and_then(|id| reopened.tiles.parent_of(id)),
        state
            .views
            .tiles
            .find_pane(&ViewFocus::View3d)
            .and_then(|id| state.views.tiles.parent_of(id))
    );
    // 단면만 배치에는 3D 뷰가 없으므로 이 배치는 쓰지 않는다
    assert!(!tiles::is_complete(&reopened, ViewLayout::SlicesOnly));
}
