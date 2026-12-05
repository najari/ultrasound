"""BAM Pk266 펄스-에코 데이터셋에서 검증에 쓸 횡파 B-스캔 줄만 내려받는다.

출처: Harvard Dataverse, doi:10.7910/DVN/NUU0WZ (CC0 1.0)
사용: python -I validation/fetch_bam_pk266.py data/bam-pk266

전체 데이터셋은 약 3.5 GB다. 이 스크립트는 횡파(Shear) Rot00·Rot90의
Y006, Y011, ..., Y076 줄(각 15개)과 좌표 벡터만 받는다. 약 155 MB.
"""
import hashlib
import json
import re
import sys
import urllib.request
from pathlib import Path

API = "https://dataverse.harvard.edu/api"
DOI = "doi:10.7910/DVN/NUU0WZ"
Y_LINES = range(6, 77, 5)          # 유효 측정 구간 Y006–Y076에서 5줄 간격
ROTATIONS = ("Rot00", "Rot90")


def wanted(name: str) -> bool:
    if name in ("X-values.csv", "Y-values.csv", "Z-values.csv"):
        return True
    m = re.fullmatch(r"Pk266_Shear_X001-X201_Y(\d{3})_(Rot\d\d)\.csv", name)
    return bool(m) and int(m.group(1)) in Y_LINES and m.group(2) in ROTATIONS


def md5(path: Path) -> str:
    h = hashlib.md5()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def main(out_dir: str) -> None:
    out = Path(out_dir)
    out.mkdir(parents=True, exist_ok=True)
    # 기본 "Python-urllib" User-Agent는 Dataverse에서 403으로 거절된다.
    opener = urllib.request.build_opener()
    opener.addheaders = [("User-Agent", "pk266-validation-fetch/1.0")]
    urllib.request.install_opener(opener)
    with urllib.request.urlopen(f"{API}/datasets/:persistentId/?persistentId={DOI}", timeout=60) as r:
        files = json.load(r)["data"]["latestVersion"]["files"]

    seen = set()
    total = 0
    for f in files:
        d = f["dataFile"]
        name = d["filename"]
        if not wanted(name) or name in seen:      # 좌표 벡터는 폴더마다 같은 이름으로 들어 있다
            continue
        seen.add(name)
        dst = out / name
        if dst.exists() and md5(dst) == d["md5"]:
            status = "있음"
        else:
            urllib.request.urlretrieve(f"{API}/access/datafile/{d['id']}", dst)
            if md5(dst) != d["md5"]:
                raise SystemExit(f"MD5 불일치: {name}")
            status = "받음"
        total += dst.stat().st_size
        print(f"{status}  {dst.stat().st_size:>10,}  {name}")
    print(f"파일 {len(seen)}개, {total / 1e6:.1f} MB")


if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) > 1 else "data/bam-pk266")
