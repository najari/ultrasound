//! 화면 시험(UI-01–UI-04). `egui_kittest`로 창 없이 화면을 그리고 위젯을 조작한다.

// 시험 파일이다. 시험 함수 밖의 도우미에서도 unwrap과 panic을 쓴다(PRD 7.3절의 예외).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;
use std::sync::Arc;

use contomo_app::engine::{Command, Event, ScanSummary, TraceView};
use contomo_app::i18n::Lang;
use contomo_app::state::{Action, AppState, Density, FontSource, Settings, Tab};
use contomo_app::{fonts, ui};
use contomo_core::{Calibration, Hertz, Meters, MetersPerSecond, ScanPlacement, Seconds};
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
    state.apply(Event::Calibrated(calibration()));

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
