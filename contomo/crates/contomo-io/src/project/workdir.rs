//! 작업 폴더(설계 문서 5.2절, DAT-03).
//!
//! 측정 중에는 프로젝트를 ZIP으로 묶지 않고 폴더에 풀어 쓴다. 항목의 이름과 내용은
//! 프로젝트 파일 안의 것과 같다. 스캔 하나는 `raw.npy`를 먼저, `meta.json`을 나중에 쓰고
//! 그 뒤에 둘을 디스크에 내린다. `meta.json`이 있고 `raw.npy`가 온전하면 그 스캔은 다 쓴
//! 것이다.
//!
//! 프로그램이 비정상으로 끝나면 폴더가 남는다. [`recover_work`]가 그 폴더에서 다 쓴
//! 스캔을 모두 읽어 프로젝트로 돌려준다.

use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};

use contomo_core::{CalibrationRecord, Project, ProjectInfo, Scan, ScanMap};

use super::{
    CalibrationDto, FORMAT_NAME, FORMAT_VERSION, InfoDto, Manifest, MapDto, ProjectFileError,
    calibration_from_dto, calibration_to_dto, from_json, invalid, invalid_by, io_error,
    map_from_dto, map_to_dto, parse_manifest, scan_from_bytes, scan_to_dto, to_json,
};
use crate::npy;

const MANIFEST: &str = "manifest.json";

/// 파일을 임시 이름으로 다 쓴 뒤 제 이름으로 바꾼다. 제 이름의 파일은 언제나 온전하다.
/// 디스크에 내리지는 않는다.
fn write_whole(path: &Path, bytes: &[u8]) -> Result<(), ProjectFileError> {
    let mut partial = path.as_os_str().to_owned();
    partial.push(".partial");
    let partial = PathBuf::from(partial);
    let mut file = File::create(&partial).map_err(io_error(&partial))?;
    file.write_all(bytes).map_err(io_error(&partial))?;
    drop(file);
    std::fs::rename(&partial, path).map_err(io_error(path))
}

/// 파일의 내용을 디스크에 내린다.
fn sync_file(path: &Path) -> Result<(), ProjectFileError> {
    // Windows에서는 쓰기로 열어야 내릴 수 있다
    let file = std::fs::OpenOptions::new()
        .write(true)
        .open(path)
        .map_err(io_error(path))?;
    file.sync_all().map_err(io_error(path))
}

/// 파일을 온전하게 쓰고 디스크에 내린다.
fn write_durably(path: &Path, bytes: &[u8]) -> Result<(), ProjectFileError> {
    write_whole(path, bytes)?;
    sync_file(path)
}

/// 폴더의 항목 목록을 디스크에 내린다. 폴더를 파일로 열 수 없는 운영체제에서는 건너뛴다.
fn sync_dir(dir: &Path) {
    if let Ok(handle) = File::open(dir) {
        let _ = handle.sync_all();
    }
}

fn calibration_path(root: &Path, number: usize) -> PathBuf {
    root.join("calibration").join(format!("{number:04}.json"))
}

fn scan_dir(root: &Path, number: usize) -> PathBuf {
    root.join("scans").join(format!("{number:04}"))
}

fn map_path(root: &Path, number: usize) -> PathBuf {
    root.join("maps")
        .join(format!("{number:04}"))
        .join("map.json")
}

/// 쓰고 있는 작업 폴더
#[derive(Debug)]
pub struct WorkDir {
    root: PathBuf,
    calibrations: usize,
    scans: usize,
}

impl WorkDir {
    /// `root`에 새 작업을 시작한다. 폴더는 없거나 비어 있어야 한다.
    pub fn create(root: &Path, info: &ProjectInfo) -> Result<Self, ProjectFileError> {
        std::fs::create_dir_all(root).map_err(io_error(root))?;
        let occupied = std::fs::read_dir(root)
            .map_err(io_error(root))?
            .next()
            .is_some();
        if occupied {
            return Err(invalid(
                MANIFEST,
                "작업 폴더가 비어 있지 않다",
                "the working folder is not empty",
            ));
        }
        for sub in ["calibration", "scans"] {
            let dir = root.join(sub);
            std::fs::create_dir(&dir).map_err(io_error(&dir))?;
        }
        let manifest = Manifest {
            format: FORMAT_NAME.to_owned(),
            format_version: FORMAT_VERSION,
            created_with: format!("contomo {}", env!("CARGO_PKG_VERSION")),
            project: InfoDto {
                name: info.name.clone(),
                structure: info.structure.clone(),
                inspector: info.inspector.clone(),
                note: info.note.clone(),
            },
            // 작업 폴더에서는 목록을 적지 않는다. 번호 순서대로 있는 것을 읽는다.
            calibrations: Vec::new(),
            scans: Vec::new(),
            maps: Vec::new(),
        };
        write_durably(&root.join(MANIFEST), &to_json(&manifest, MANIFEST)?)?;
        sync_dir(root);
        Ok(Self {
            root: root.to_owned(),
            calibrations: 0,
            scans: 0,
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// 다 쓴 스캔의 수
    pub fn scan_count(&self) -> usize {
        self.scans
    }

    /// 교정 기록을 더하고 그 번호(0부터)를 돌려준다.
    pub fn add_calibration(
        &mut self,
        record: &CalibrationRecord,
    ) -> Result<usize, ProjectFileError> {
        let path = calibration_path(&self.root, self.calibrations + 1);
        let entry = format!("calibration/{:04}.json", self.calibrations + 1);
        write_durably(&path, &to_json(&calibration_to_dto(record), &entry)?)?;
        sync_dir(&self.root.join("calibration"));
        self.calibrations += 1;
        Ok(self.calibrations - 1)
    }

    /// 스캔 하나를 쓰고 디스크에 내린다. 이 함수가 돌아온 뒤에는 프로그램이 어떻게
    /// 끝나도 그 스캔이 복구된다.
    pub fn append_scan(&mut self, scan: &Scan) -> Result<usize, ProjectFileError> {
        if scan.calibration.is_some_and(|c| c >= self.calibrations) {
            return Err(invalid(
                MANIFEST,
                "스캔이 없는 교정을 가리킨다",
                "the scan refers to a calibration that does not exist",
            ));
        }
        let number = self.scans + 1;
        let dir = scan_dir(&self.root, number);
        let entry = format!("scans/{number:04}");
        // 앞선 실행이 쓰다 만 폴더가 남아 있을 수 있다
        if dir.exists() {
            std::fs::remove_dir_all(&dir).map_err(io_error(&dir))?;
        }
        std::fs::create_dir(&dir).map_err(io_error(&dir))?;

        let frame = &scan.frame;
        let mut raw = Vec::with_capacity(128 + frame.samples().len() * 2);
        npy::write_i16_2d(
            &mut raw,
            frame.n_pairs() as usize,
            frame.n_samples() as usize,
            frame.samples(),
        )
        .map_err(|source| ProjectFileError::Npy {
            entry: format!("{entry}/raw.npy"),
            source,
        })?;
        let meta = to_json(&scan_to_dto(scan), &format!("{entry}/meta.json"))?;
        // 둘을 먼저 쓰고 나서 디스크에 내린다. 쓰기만 끝나면 프로세스가 죽어도 남으므로,
        // 받은 프레임이 복구되지 않는 틈이 디스크를 기다리는 시간만큼 줄어든다.
        // meta.json이 생기는 순간이 이 스캔을 다 쓴 순간이다.
        let (raw_path, meta_path) = (dir.join("raw.npy"), dir.join("meta.json"));
        write_whole(&raw_path, &raw)?;
        write_whole(&meta_path, &meta)?;
        sync_file(&raw_path)?;
        sync_file(&meta_path)?;
        sync_dir(&dir);
        sync_dir(&self.root.join("scans"));
        self.scans = number;
        Ok(number - 1)
    }

    /// 맵 하나의 정의와 칸을 쓴다. `index`번째(0부터) 맵을 덮어쓴다. 칸이 바뀔 때마다 부른다.
    pub fn write_map(&mut self, index: usize, map: &ScanMap) -> Result<(), ProjectFileError> {
        let entry = format!("maps/{:04}/map.json", index + 1);
        if map.cells().iter().flatten().any(|&scan| scan >= self.scans) {
            return Err(invalid(
                &entry,
                "칸이 아직 쓰지 않은 스캔을 가리킨다",
                "a cell refers to a scan that has not been written yet",
            ));
        }
        let path = map_path(&self.root, index + 1);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(io_error(dir))?;
        }
        write_durably(&path, &to_json(&map_to_dto(map), &entry)?)
    }

    /// 작업 폴더를 지운다. 프로젝트 파일로 저장한 뒤에 부른다.
    pub fn discard(self) -> Result<(), ProjectFileError> {
        std::fs::remove_dir_all(&self.root).map_err(io_error(&self.root))
    }
}

/// 작업 폴더에서 되찾은 것
#[derive(Debug)]
pub struct Recovered {
    pub project: Project,
    /// 쓰다 만 스캔의 수. 버렸다.
    pub incomplete: usize,
}

fn read(path: &Path) -> Result<Vec<u8>, ProjectFileError> {
    std::fs::read(path).map_err(io_error(path))
}

/// 작업 폴더에서 프로젝트를 복구한다. 다 쓴 스캔은 모두 돌아온다.
pub fn recover_work(root: &Path) -> Result<Recovered, ProjectFileError> {
    let manifest_path = root.join(MANIFEST);
    if !manifest_path.is_file() {
        return Err(ProjectFileError::NotAProject);
    }
    let manifest = parse_manifest(&read(&manifest_path)?)?;

    let mut calibrations = Vec::new();
    loop {
        let number = calibrations.len() + 1;
        let path = calibration_path(root, number);
        if !path.is_file() {
            break;
        }
        let entry = format!("calibration/{number:04}.json");
        let dto: CalibrationDto = from_json(&read(&path)?, &entry)?;
        calibrations.push(calibration_from_dto(dto, &entry)?);
    }

    let mut scans = Vec::new();
    // 작업 폴더의 스캔 번호(1부터)가 복구한 목록의 몇 번째인지. 버린 스캔은 `None`이다.
    let mut kept: Vec<Option<usize>> = Vec::new();
    let mut incomplete = 0;
    for number in 1.. {
        let dir = scan_dir(root, number);
        if !dir.is_dir() {
            break;
        }
        kept.push(None);
        let (meta, raw) = (dir.join("meta.json"), dir.join("raw.npy"));
        // meta.json이 없으면 쓰다 만 스캔이다
        if !(meta.is_file() && raw.is_file()) {
            incomplete += 1;
            continue;
        }
        let entry = format!("scans/{number:04}");
        match scan_from_bytes(&read(&meta)?, &read(&raw)?, &entry) {
            Ok(mut scan) => {
                if scan.calibration.is_some_and(|c| c >= calibrations.len()) {
                    scan.calibration = None;
                }
                kept[number - 1] = Some(scans.len());
                scans.push(scan);
            }
            Err(_) => incomplete += 1,
        }
    }

    // 맵의 칸은 작업 폴더의 스캔 번호를 가리킨다. 복구한 목록의 번호로 바꾸고, 버린 스캔이나
    // 자리를 모르는 스캔을 가리키던 칸은 비운다.
    let mut maps = Vec::new();
    loop {
        let number = maps.len() + 1;
        let path = map_path(root, number);
        if !path.is_file() {
            break;
        }
        let entry = format!("maps/{number:04}/map.json");
        let dto: MapDto = from_json(&read(&path)?, &entry)?;
        let map = map_from_dto(dto, &entry)?;
        let cells = map
            .cells()
            .iter()
            .map(|cell| {
                cell.and_then(|scan| kept.get(scan).copied().flatten())
                    .filter(|&scan| scans[scan].placement.is_some())
            })
            .collect();
        maps.push(map.with_cells(cells).map_err(|e| invalid_by(&entry, &e))?);
    }

    let project = Project {
        info: ProjectInfo {
            name: manifest.project.name,
            structure: manifest.project.structure,
            inspector: manifest.project.inspector,
            note: manifest.project.note,
        },
        calibrations,
        scans,
        maps,
        // 주석은 연 프로젝트에만 붙는다. 작업 폴더에는 없다.
        annotations: Vec::new(),
    };
    project.validate().map_err(|e| invalid_by(MANIFEST, &e))?;
    Ok(Recovered {
        project,
        incomplete,
    })
}

/// `parent` 아래에 남아 있는 작업 폴더들. 이름 순서다.
pub fn work_sessions(parent: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(parent) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.join(MANIFEST).is_file())
        .collect();
    found.sort();
    found
}

#[cfg(test)]
mod tests {
    use contomo_core::{
        Calibration, Hertz, Meters, MetersPerSecond, ProbeGeometry, RawFrame, Seconds, WaveMode,
    };

    use super::*;
    use crate::{open_project, save_project};

    /// 시험이 끝나면 지우는 임시 폴더
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("contomo-work-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn scan(seed: i16, calibration: Option<usize>) -> Scan {
        let geometry = ProbeGeometry::linear(
            4,
            Meters::from_mm(30.0),
            WaveMode::Shear,
            Hertz::new(50.0e3),
        )
        .unwrap();
        let n_pairs = geometry.pair_count() as u32;
        let samples: Vec<i16> = (0..n_pairs * 64)
            .map(|i| (i as i16).wrapping_mul(31).wrapping_add(seed))
            .collect();
        Scan {
            label: format!("측정 {seed}"),
            frame: RawFrame::new(seed as u64, n_pairs, 64, Hertz::new(1.0e6), samples).unwrap(),
            geometry,
            placement: None,
            note: String::new(),
            calibration,
        }
    }

    fn record() -> CalibrationRecord {
        CalibrationRecord::bare(
            Calibration::manual(MetersPerSecond::new(2700.0), Seconds::from_micros(16.0)).unwrap(),
        )
    }

    fn info() -> ProjectInfo {
        ProjectInfo {
            name: "교각 3".to_owned(),
            ..ProjectInfo::default()
        }
    }

    #[test]
    fn dat_03_every_finished_scan_comes_back() {
        let dir = TempDir::new("finished");
        let root = dir.path().join("work");
        let mut work = WorkDir::create(&root, &info()).unwrap();
        let cal = work.add_calibration(&record()).unwrap();
        let scans: Vec<Scan> = (1..=5).map(|n| scan(n, Some(cal))).collect();
        for (index, s) in scans.iter().enumerate() {
            assert_eq!(work.append_scan(s).unwrap(), index);
        }
        // 닫는 절차 없이 그대로 둔다. 프로세스가 죽은 것과 같다.
        drop(work);

        let recovered = recover_work(&root).unwrap();
        assert_eq!(recovered.incomplete, 0);
        assert_eq!(recovered.project.info.name, "교각 3");
        assert_eq!(recovered.project.calibrations, vec![record()]);
        assert_eq!(recovered.project.scans, scans);

        // 복구한 것은 프로젝트 파일로 저장되고 다시 열린다
        let file = dir.path().join("recovered.contomo");
        save_project(&file, &recovered.project).unwrap();
        assert_eq!(open_project(&file).unwrap(), recovered.project);
    }

    #[test]
    fn dat_03_a_half_written_scan_is_dropped_and_the_rest_survive() {
        let dir = TempDir::new("partial");
        let root = dir.path().join("work");
        let mut work = WorkDir::create(&root, &info()).unwrap();
        let scans: Vec<Scan> = (1..=3).map(|n| scan(n, None)).collect();
        for s in &scans {
            work.append_scan(s).unwrap();
        }
        drop(work);

        // 넷째 스캔을 쓰다가 죽었다: raw.npy는 잘렸고 meta.json은 없다
        let fourth = root.join("scans").join("0004");
        std::fs::create_dir(&fourth).unwrap();
        std::fs::write(fourth.join("raw.npy.partial"), [0x93, b'N', b'U']).unwrap();
        let recovered = recover_work(&root).unwrap();
        assert_eq!(recovered.project.scans, scans);
        assert_eq!(recovered.incomplete, 1);

        // meta.json까지 있는데 raw.npy가 잘린 경우도 버린다
        std::fs::write(fourth.join("raw.npy"), [0x93, b'N', b'U']).unwrap();
        std::fs::copy(
            root.join("scans").join("0003").join("meta.json"),
            fourth.join("meta.json"),
        )
        .unwrap();
        let recovered = recover_work(&root).unwrap();
        assert_eq!(recovered.project.scans, scans);
        assert_eq!(recovered.incomplete, 1);
    }

    #[test]
    fn ui_08_a_map_in_the_work_folder_comes_back_with_its_cells() {
        use contomo_core::{Meters as M, ScanPlacement};
        let dir = TempDir::new("map");
        let root = dir.path().join("work");
        let mut work = WorkDir::create(&root, &info()).unwrap();
        let mut map =
            ScanMap::new("북면", (M::ZERO, M::ZERO), (M::new(0.1), M::new(0.1)), 3, 1).unwrap();
        // 아직 쓰지 않은 스캔을 가리킬 수 없다
        map.set_cell(0, 0, Some(0)).unwrap();
        assert!(work.write_map(0, &map).is_err());

        for col in 0..3u32 {
            let mut s = scan(col as i16 + 1, None);
            s.placement = Some(ScanPlacement {
                x: M::new(0.1 * f64::from(col)),
                y: M::ZERO,
                rotation_deg: 0.0,
            });
            let index = work.append_scan(&s).unwrap();
            map.set_cell(col, 0, Some(index)).unwrap();
            // 칸을 잴 때마다 맵을 다시 쓴다
            work.write_map(0, &map).unwrap();
        }
        // 가운데 칸을 지우고 다시 쟀다. 앞의 스캔은 남고 칸은 새 스캔을 가리킨다.
        let mut again = scan(9, None);
        again.placement = Some(ScanPlacement {
            x: M::new(0.1),
            y: M::ZERO,
            rotation_deg: 0.0,
        });
        let index = work.append_scan(&again).unwrap();
        map.set_cell(1, 0, Some(index)).unwrap();
        work.write_map(0, &map).unwrap();
        drop(work);

        let recovered = recover_work(&root).unwrap();
        assert_eq!(recovered.project.scans.len(), 4);
        assert_eq!(recovered.project.maps, vec![map.clone()]);
        assert_eq!(recovered.project.maps[0].cell(1, 0), Some(3));

        // 둘째 스캔의 파일이 깨졌으면 그 스캔을 버리고, 뒤 스캔을 가리키는 칸은 번호를 맞춘다
        std::fs::write(root.join("scans").join("0002").join("raw.npy"), [0u8; 4]).unwrap();
        let recovered = recover_work(&root).unwrap();
        assert_eq!(recovered.incomplete, 1);
        assert_eq!(recovered.project.scans.len(), 3);
        let cells = recovered.project.maps[0].cells();
        assert_eq!(cells, [Some(0), Some(2), Some(1)]);
        assert_eq!(recovered.project.scans[2].frame, again.frame);
    }

    #[test]
    fn dat_03_work_folders_are_found_and_misuse_is_refused() {
        let dir = TempDir::new("sessions");
        assert!(work_sessions(dir.path()).is_empty());
        assert!(work_sessions(&dir.path().join("없는 폴더")).is_empty());
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        let mut first = WorkDir::create(&a, &info()).unwrap();
        WorkDir::create(&b, &info()).unwrap();
        std::fs::create_dir(dir.path().join("c")).unwrap();
        assert_eq!(work_sessions(dir.path()), vec![a.clone(), b.clone()]);

        // 쓰던 폴더에 새 작업을 시작할 수 없다
        assert!(matches!(
            WorkDir::create(&a, &info()),
            Err(ProjectFileError::Invalid { .. })
        ));
        // 없는 교정을 가리키는 스캔은 받지 않는다
        assert!(first.append_scan(&scan(1, Some(0))).is_err());
        assert_eq!(first.scan_count(), 0);
        // 작업 폴더가 아닌 곳
        assert!(matches!(
            recover_work(&dir.path().join("c")),
            Err(ProjectFileError::NotAProject)
        ));
        first.discard().unwrap();
        assert_eq!(work_sessions(dir.path()), vec![b]);
    }
}
