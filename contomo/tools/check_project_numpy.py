"""AT-02의 뒷부분: ConTomo 프로젝트 파일이 numpy.load로 열리는지 확인한다.

    python -I tools/check_project_numpy.py <프로젝트.contomo> [<원본 CSV>]
    python -I tools/check_project_numpy.py --self-test <contomo-cli 실행 파일>

--self-test는 공개 데이터 없이 돌린다. Pk266과 같은 모양의 작은 CSV를 만들어 contomo-cli로
가져온 뒤 그 프로젝트 파일을 확인한다. CI가 이 방식으로 돌린다.

- 프로젝트 파일을 numpy.load로 연다(.npz와 같은 구조다).
- manifest.json의 형식 이름과 버전, 스캔마다의 배열 모양과 자료형을 확인한다.
- 원본 CSV를 주면 그 줄의 원시 파형이 비트 단위로 같은지 견준다.

모두 맞으면 종료 코드 0, 아니면 1이다.
"""
import json
import subprocess
import sys
import tempfile
from pathlib import Path

import numpy as np


# 이 스크립트가 아는 형식 버전(docs/file-format.md)
KNOWN_VERSIONS = (1, 2, 3, 4, 5)


def main(project_path, csv_path=None):
    # 파일을 닫아야 Windows에서 임시 폴더를 지울 수 있다
    with np.load(project_path, allow_pickle=False) as archive:
        return check(archive, project_path, csv_path)


def check(archive, project_path, csv_path):
    manifest = json.loads(bytes(archive["manifest.json"]))
    assert manifest["format"] == "contomo-project", manifest["format"]
    assert manifest["format_version"] in KNOWN_VERSIONS, manifest["format_version"]

    scans = manifest["scans"]
    assert scans, "스캔이 없다"
    labels = {}
    for directory in scans:
        meta = json.loads(bytes(archive[f"{directory}/meta.json"]))
        raw = archive[f"{directory}/raw"]          # NpzFile은 .npy 확장자를 떼고 찾는다
        assert raw.dtype == np.dtype("<i2"), raw.dtype
        assert raw.shape == (meta["frame"]["n_pairs"], meta["frame"]["n_samples"]), raw.shape
        labels[meta["label"]] = raw
    print(f"{project_path}: 스캔 {len(scans)}개를 numpy.load로 열었다")

    if csv_path is not None:
        table = np.loadtxt(csv_path, delimiter=",")
        measured = np.flatnonzero(table.any(axis=1))
        compared = 0
        for row in measured:
            suffix = f" X{10 * row:04d}"
            match = [raw for label, raw in labels.items() if label.endswith(suffix)]
            assert match, f"X = {10 * row} mm의 스캔이 없다"
            # 같은 X가 여러 줄에 있으면 어느 하나는 이 CSV의 것이어야 한다
            assert any(np.array_equal(raw[0], table[row].astype(np.int16)) for raw in match), suffix
            compared += 1
        print(f"{csv_path}: 원시 파형 {compared}개가 비트 단위로 같다")
    return 0

def self_test(cli):
    """작은 CSV를 만들어 contomo-cli로 가져오고 그 결과를 확인한다."""
    rng = np.random.default_rng(1)
    table = rng.integers(-32768, 32768, size=(12, 256)).astype(np.float64)
    table[[0, 1, 11]] = 0.0                      # 재지 않은 자리
    with tempfile.TemporaryDirectory() as directory:
        csv_path = Path(directory) / "Pk266_Shear_X001-X201_Y041_Rot00.csv"
        project_path = Path(directory) / "self-test.contomo"
        np.savetxt(csv_path, table, delimiter=",", fmt="%.1f")
        subprocess.run([cli, "import", "pk266", str(csv_path), "-o", str(project_path)], check=True)
        return main(str(project_path), str(csv_path))


if __name__ == "__main__":
    try:
        if len(sys.argv) == 3 and sys.argv[1] == "--self-test":
            sys.exit(self_test(sys.argv[2]))
        sys.exit(main(*sys.argv[1:3]))
    except AssertionError as error:
        print(f"실패: {error}")
        sys.exit(1)
