//! 저장 스레드(설계 문서 10.2절).
//!
//! 측정 중에 저장하는 스캔을 작업 폴더에 풀어 쓴다(DAT-03). 디스크가 느려도 장치
//! 스레드와 처리 스레드가 기다리지 않는다. 프로그램이 비정상으로 끝나 남은 작업 폴더는
//! 다음에 시작할 때 프로젝트 파일로 옮겨 둔다.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use contomo_core::{
    CalibrationRecord, ProbeGeometry, ProjectInfo, RawFrame, Scan, ScanMap, ScanPlacement,
};
use contomo_io::WorkDir;
use crossbeam_channel::{Receiver, Sender};

use crate::engine::Event;
use contomo_core::{Explain, Message};

/// 남은 공간이 이보다 적으면 경고한다(설계 문서 10.3절).
pub const DISK_WARN_BYTES: u64 = 500 * 1024 * 1024;
/// 남은 공간이 이보다 적으면 저장을 막는다.
pub const DISK_STOP_BYTES: u64 = 100 * 1024 * 1024;

/// 저장 공간의 상태
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DiskState {
    #[default]
    Ok,
    /// 500 MB 아래. 저장은 된다.
    Low,
    /// 100 MB 아래. 저장을 막았다.
    Full,
}

impl DiskState {
    pub fn of(free_bytes: u64) -> Self {
        if free_bytes < DISK_STOP_BYTES {
            Self::Full
        } else if free_bytes < DISK_WARN_BYTES {
            Self::Low
        } else {
            Self::Ok
        }
    }
}

/// 저장 스레드가 받는 일
pub(crate) enum StoreCommand {
    /// 측정 원천이 바뀌었다. 이 뒤의 스캔은 이 기하로 저장한다.
    Begin {
        geometry: Box<ProbeGeometry>,
        name: String,
    },
    /// 지금 쓰는 교정. 연속 저장하는 프레임에 붙인다.
    Calibration(CalibrationRecord),
    /// 연속 저장 중에 받은 프레임
    Frame(Arc<RawFrame>),
    /// 사용자가 저장한 프레임과 그 프레임을 볼 때 쓴 교정
    Scan {
        frame: Arc<RawFrame>,
        record: CalibrationRecord,
    },
    /// 저장한 스캔을 프로젝트 파일로 묶는다. 사용자가 적은 프로젝트 정보를 함께 쓴다.
    Pack { path: PathBuf, info: ProjectInfo },
    /// 새 격자 스캔을 시작한다. 칸이 모두 빈 격자를 준다.
    MapDefine(ScanMap),
    /// 격자의 한 칸을 잰 프레임. 스캔으로 저장하고 칸이 그 스캔을 가리키게 한다.
    MapCell {
        col: u32,
        row: u32,
        frame: Arc<RawFrame>,
        record: CalibrationRecord,
        placement: ScanPlacement,
    },
    /// 격자의 한 칸을 비운다. 스캔은 지우지 않는다.
    MapClear { col: u32, row: u32 },
}

/// 쓰고 있는 작업 폴더 하나
struct Session {
    work: WorkDir,
    /// 다른 프로그램이 이 폴더를 남은 작업으로 보고 가져가지 못하게 잠근 파일
    lock: File,
    /// 마지막으로 쓴 교정과 그 번호
    last: Option<(CalibrationRecord, usize)>,
    /// 이 작업 폴더에 쓴 맵의 수
    maps: usize,
}

pub(crate) struct Storage {
    /// 작업 폴더들을 두는 곳. 없으면 저장하지 않는다.
    root: Option<PathBuf>,
    /// 시험에서 남은 공간을 정해 준다.
    free_override: Option<u64>,
    events: Sender<Event>,
    wake: Arc<dyn Fn() + Send + Sync>,
    /// 연속 저장을 하는 중인지. 공간이 모자라면 끈다.
    recording: Arc<AtomicBool>,
    geometry: Option<ProbeGeometry>,
    name: String,
    record: Option<CalibrationRecord>,
    session: Option<Session>,
    /// 지금 재는 격자와, 작업 폴더에서의 그 번호(한 칸이라도 쓴 뒤에 정해진다). 칸은 작업
    /// 폴더의 스캔 번호를 가리킨다.
    map: Option<(Option<usize>, ScanMap)>,
    serial: u32,
    disk: DiskState,
}

/// 두 교정이 같은 것으로 볼 만큼 가까운가. 자동 교정은 프레임마다 값이 조금씩 달라서,
/// 연속 저장에서 프레임마다 교정 기록이 하나씩 생기지 않게 한다.
fn close(a: &CalibrationRecord, b: &CalibrationRecord) -> bool {
    let (ca, cb) = (a.calibration, b.calibration);
    let velocity = (ca.velocity().value() - cb.velocity().value()).abs() / cb.velocity().value();
    let zero = (ca.zero_time().as_micros() - cb.zero_time().as_micros()).abs();
    velocity <= 0.002 && zero <= 0.2
}

fn lock_path(dir: &Path) -> PathBuf {
    dir.join("lock")
}

impl Storage {
    pub(crate) fn new(
        root: Option<PathBuf>,
        free_override: Option<u64>,
        events: Sender<Event>,
        wake: Arc<dyn Fn() + Send + Sync>,
        recording: Arc<AtomicBool>,
    ) -> Self {
        Self {
            root,
            free_override,
            events,
            wake,
            recording,
            geometry: None,
            name: String::new(),
            record: None,
            session: None,
            map: None,
            serial: 0,
            disk: DiskState::Ok,
        }
    }

    fn emit(&self, event: Event) {
        // 화면이 사라졌으면 받을 곳이 없다. 저장은 계속한다.
        let _ = self.events.send(event);
        (self.wake)();
    }

    fn fail(&self, reason: impl Explain) {
        let reason = Message::of(&reason);
        tracing::warn!("저장 실패: {}", crate::activity::scrub(&reason.ko));
        self.emit(Event::Failed(reason));
    }

    pub(crate) fn run(&mut self, commands: &Receiver<StoreCommand>) {
        self.recover_leftovers();
        for command in commands {
            match command {
                StoreCommand::Begin { geometry, name } => {
                    self.park();
                    self.map = None;
                    self.geometry = Some(*geometry);
                    self.name = name;
                    // 저장한 스캔의 수는 화면이 장치를 바꿀 때 스스로 0으로 돌린다
                    self.record = None;
                }
                StoreCommand::Calibration(record) => self.record = Some(record),
                StoreCommand::Frame(frame) => {
                    let record = self.record;
                    self.store(&frame, record, false, None);
                }
                StoreCommand::Scan { frame, record } => {
                    self.store(&frame, Some(record), true, None);
                }
                StoreCommand::Pack { path, info } => self.pack(&path, info),
                StoreCommand::MapDefine(map) => self.map = Some((None, map)),
                StoreCommand::MapCell {
                    col,
                    row,
                    frame,
                    record,
                    placement,
                } => {
                    let label = format!("맵 {}열 {}행", col + 1, row + 1);
                    let stored = self.store(&frame, Some(record), true, Some((placement, label)));
                    if let Some(scan) = stored {
                        self.update_map(col, row, Some(scan));
                    }
                }
                StoreCommand::MapClear { col, row } => self.update_map(col, row, None),
            }
        }
        // 화면이 닫혔다. 저장하지 않은 스캔이 있으면 프로젝트 파일로 옮겨 둔다.
        self.park();
    }

    /// 앞선 실행이 남긴 작업 폴더를 프로젝트 파일로 옮긴다(DAT-03).
    fn recover_leftovers(&mut self) {
        let Some(root) = self.root.clone() else {
            return;
        };
        for dir in contomo_io::work_sessions(&root) {
            // 잠겨 있으면 다른 프로그램이 지금 쓰는 폴더다
            let Ok(lock) = File::options()
                .create(true)
                .truncate(false)
                .write(true)
                .open(lock_path(&dir))
            else {
                continue;
            };
            if lock.try_lock().is_err() {
                continue;
            }
            self.move_to_file(&root, &dir, lock);
        }
    }

    /// 작업 폴더 하나를 `recovered` 아래의 프로젝트 파일로 옮기고 폴더를 지운다.
    fn move_to_file(&self, root: &Path, dir: &Path, lock: File) {
        let recovered = match contomo_io::recover_work(dir) {
            Ok(recovered) => recovered,
            Err(reason) => {
                return self.fail(
                    Message::new(
                        format!("작업 폴더 {}를 복구하지 못했다", dir.display()),
                        format!("Could not recover the work folder {}", dir.display()),
                    )
                    .then(&Message::of(&reason)),
                );
            }
        };
        let scans = recovered.project.scans.len();
        let mut moved = None;
        if scans > 0 {
            let folder = root.join("recovered");
            let name = dir
                .file_name()
                .map_or_else(|| "work".to_owned(), |n| n.to_string_lossy().into_owned());
            let path = folder.join(format!("{name}.contomo"));
            let saved = std::fs::create_dir_all(&folder)
                .map_err(|e| Message::of(&e))
                .and_then(|()| {
                    contomo_io::save_project(&path, &recovered.project).map_err(|e| Message::of(&e))
                });
            if let Err(reason) = saved {
                // 옮기지 못했으면 폴더를 그대로 둔다. 다음에 다시 해 본다.
                return self.fail(Message::prefixed(path.display(), &reason));
            }
            moved = Some(path);
        }
        drop(lock);
        if let Err(reason) = std::fs::remove_dir_all(dir) {
            self.fail(Message::prefixed(dir.display(), &Message::of(&reason)));
        }
        // 폴더를 지운 뒤에 알린다. 알림을 받았을 때는 옮기는 일이 다 끝나 있어야 한다.
        if let Some(path) = moved {
            self.emit(Event::Recovered {
                path,
                scans,
                incomplete: recovered.incomplete,
            });
        }
    }

    /// 쓰던 작업 폴더를 닫는다. 스캔이 있으면 프로젝트 파일로 옮겨 둔다.
    fn park(&mut self) {
        let (Some(session), Some(root)) = (self.session.take(), self.root.clone()) else {
            return;
        };
        let dir = session.work.root().to_owned();
        self.move_to_file(&root, &dir, session.lock);
    }

    fn free_space(&self, root: &Path) -> Option<u64> {
        self.free_override
            .or_else(|| fs4::available_space(root).ok())
    }

    /// 남은 공간을 보고 저장해도 되는지 돌려준다(설계 문서 10.3절).
    fn disk_allows(&mut self, root: &Path) -> bool {
        // 공간을 알 수 없으면 막지 않는다
        let state = self.free_space(root).map_or(DiskState::Ok, DiskState::of);
        if state != self.disk {
            self.disk = state;
            self.emit(Event::Disk(state));
        }
        if state == DiskState::Full {
            if self.recording.swap(false, Ordering::SeqCst) {
                self.emit(Event::Recording(false));
            }
            return false;
        }
        true
    }

    fn open_session(&mut self, root: &Path) -> Result<&mut Session, Message> {
        if self.session.is_none() {
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            self.serial += 1;
            let dir = root.join(format!("{stamp}-{}-{}", std::process::id(), self.serial));
            let info = ProjectInfo {
                name: self.name.clone(),
                ..ProjectInfo::default()
            };
            let work = WorkDir::create(&dir, &info).map_err(|e| Message::of(&e))?;
            let lock = File::create(lock_path(&dir)).map_err(|e| Message::of(&e))?;
            lock.try_lock()
                .map_err(|e| Message::of(&std::io::Error::from(e)))?;
            self.session = Some(Session {
                work,
                lock,
                last: None,
                maps: 0,
            });
        }
        self.session.as_mut().ok_or_else(|| {
            Message::new(
                "작업 폴더를 만들지 못했다",
                "Could not create the work folder",
            )
        })
    }

    /// 격자의 칸이 가리키는 스캔을 바꾸고 맵을 작업 폴더에 다시 쓴다.
    fn update_map(&mut self, col: u32, row: u32, scan: Option<usize>) {
        let (Some((number, map)), Some(session)) = (&mut self.map, &mut self.session) else {
            return;
        };
        let written = map
            .set_cell(col, row, scan)
            .map_err(|e| Message::of(&e))
            .and_then(|_| {
                let index = *number.get_or_insert_with(|| {
                    session.maps += 1;
                    session.maps - 1
                });
                session
                    .work
                    .write_map(index, map)
                    .map_err(|e| Message::of(&e))
            });
        if let Err(reason) = written {
            self.fail(reason);
        }
    }

    /// 프레임 하나를 스캔으로 저장하고 작업 폴더에서의 그 번호를 돌려준다. `exact`면 교정을
    /// 값이 같을 때만 다시 쓴다. `placed`는 탐촉자를 댄 자리와 스캔의 이름이다.
    fn store(
        &mut self,
        frame: &Arc<RawFrame>,
        record: Option<CalibrationRecord>,
        exact: bool,
        placed: Option<(ScanPlacement, String)>,
    ) -> Option<usize> {
        let stop = |this: &Self, reason: Message| {
            this.fail(reason);
            None
        };
        let Some(root) = self.root.clone() else {
            return stop(
                self,
                Message::new(
                    "작업 폴더가 정해지지 않아 저장할 수 없다",
                    "Cannot save because no work folder is set",
                ),
            );
        };
        let Some(geometry) = self.geometry.clone() else {
            return stop(
                self,
                Message::new(
                    "측정 장치가 정해지지 않아 저장할 수 없다",
                    "Cannot save because no measuring device is set",
                ),
            );
        };
        if let Err(reason) = std::fs::create_dir_all(&root) {
            return stop(
                self,
                Message::prefixed(root.display(), &Message::of(&reason)),
            );
        }
        if !self.disk_allows(&root) {
            return stop(
                self,
                Message::new(
                    "저장 공간이 100 MB 아래여서 저장하지 않았다. 공간을 비운 뒤 다시 저장한다",
                    "Not saved: less than 100 MB of storage is free. Free some space and save again",
                ),
            );
        }
        let written = (|| -> Result<usize, Message> {
            let session = self.open_session(&root)?;
            let calibration = match record {
                None => None,
                Some(record) => match session.last {
                    Some((last, index)) if last == record || (!exact && close(&last, &record)) => {
                        Some(index)
                    }
                    _ => {
                        let index = session
                            .work
                            .add_calibration(&record)
                            .map_err(|e| Message::of(&e))?;
                        session.last = Some((record, index));
                        Some(index)
                    }
                },
            };
            let (placement, label) = match placed {
                Some((placement, label)) => (Some(placement), label),
                None => (None, format!("측정 {:04}", session.work.scan_count() + 1)),
            };
            let scan = Scan {
                label,
                frame: RawFrame::clone(frame),
                geometry,
                placement,
                note: String::new(),
                calibration,
            };
            session.work.append_scan(&scan).map_err(|e| Message::of(&e))
        })();
        match written {
            Ok(index) => {
                self.emit(Event::Stored { scans: index + 1 });
                Some(index)
            }
            Err(reason) => {
                // 쓰지 못하면 연속 저장을 멈춘다. 프레임마다 같은 오류를 내지 않는다.
                if self.recording.swap(false, Ordering::SeqCst) {
                    self.emit(Event::Recording(false));
                }
                self.fail(reason);
                None
            }
        }
    }

    /// 저장한 스캔을 프로젝트 파일로 묶고 작업 폴더를 지운다.
    fn pack(&mut self, path: &Path, info: ProjectInfo) {
        let Some(session) = self.session.take() else {
            return self.fail(Message::new(
                "저장한 스캔이 없다",
                "There are no saved scans",
            ));
        };
        let dir = session.work.root().to_owned();
        let packed = contomo_io::recover_work(&dir).and_then(|mut recovered| {
            // 이름을 적지 않았으면 장치 이름으로 만든 작업 폴더의 이름을 둔다
            if info.name.is_empty() {
                recovered.project.info = ProjectInfo {
                    name: recovered.project.info.name,
                    ..info
                };
            } else {
                recovered.project.info = info;
            }
            contomo_io::save_project(path, &recovered.project)
        });
        match packed {
            Ok(()) => {
                drop(session);
                if let Err(reason) = std::fs::remove_dir_all(&dir) {
                    self.fail(Message::prefixed(dir.display(), &Message::of(&reason)));
                }
                // 묶은 스캔을 가리키던 칸은 새 작업 폴더에 없다. 격자를 비워 둔다.
                if let Some((number, map)) = &mut self.map {
                    *number = None;
                    if let Ok(empty) =
                        ScanMap::new(map.name(), map.origin(), map.step(), map.cols(), map.rows())
                    {
                        *map = empty;
                    }
                }
                self.emit(Event::Saved(path.to_owned()));
                self.emit(Event::Stored { scans: 0 });
            }
            Err(reason) => {
                // 묶지 못했으면 작업 폴더를 그대로 쓴다
                self.session = Some(session);
                self.fail(reason);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nfr_06_disk_thresholds_follow_the_design() {
        let mb = 1024 * 1024;
        assert_eq!(DiskState::of(u64::MAX), DiskState::Ok);
        assert_eq!(DiskState::of(500 * mb), DiskState::Ok);
        assert_eq!(DiskState::of(500 * mb - 1), DiskState::Low);
        assert_eq!(DiskState::of(100 * mb), DiskState::Low);
        assert_eq!(DiskState::of(100 * mb - 1), DiskState::Full);
        assert_eq!(DiskState::of(0), DiskState::Full);
    }
}
