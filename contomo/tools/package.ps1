# ConTomo 휴대용 묶음을 만든다(NFR-12의 일부).
#
# 릴리스 빌드한 실행 파일 둘과 사용 설명서, 쓴 외부 크레이트의 목록과 라이선스를 ZIP 하나로
# 묶는다. 풀어서 바로 실행하며 네트워크가 필요 없다. 설치 파일(NFR-12의 "설치 파일 하나")은
# 아니다. 설치 파일을 만들 도구를 정하면 이 묶음의 내용을 그대로 넣는다.
#
# 쓰는 법(contomo 폴더에서): pwsh tools/package.ps1 [-OutDir <폴더>] [-SkipBuild]
# Windows에서는 contomo-app.exe와 contomo-cli.exe를, 다른 운영체제에서는 확장자 없는 파일을 넣는다.

param(
    [string]$OutDir = "target/package",
    [switch]$SkipBuild
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

# 이 장비에서 빌드하는 대상의 의존만 본다
$hostTarget = (rustc -vV | Select-String '^host: ').Line.Substring(6).Trim()
$metadata = cargo metadata --format-version 1 --locked --filter-platform $hostTarget |
    ConvertFrom-Json -AsHashtable
$version = ($metadata.packages | Where-Object { $_.name -eq 'contomo-app' }).version
$windows = $IsWindows -or ($env:OS -eq 'Windows_NT')
$exe = if ($windows) { '.exe' } else { '' }
$platform = if ($windows) { 'windows-x64' } elseif ($IsMacOS) { 'macos' } else { 'linux-x64' }
$name = "ConTomo-$version-$platform"

if (-not $SkipBuild) {
    cargo build --release --locked -p contomo-app -p contomo-cli
    if ($LASTEXITCODE -ne 0) { throw "빌드에 실패했다" }
}

$stage = Join-Path $OutDir $name
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Force $stage | Out-Null

foreach ($bin in 'contomo-app', 'contomo-cli') {
    $path = "target/release/$bin$exe"
    if (-not (Test-Path $path)) { throw "$path 가 없다. -SkipBuild 없이 다시 실행한다" }
    Copy-Item $path $stage
}
Copy-Item docs/manual.md (Join-Path $stage 'manual.md')

# 두 실행 파일이 쓰는 외부 크레이트. 의존 그래프를 두 패키지에서부터 따라간다.
$nodes = @{}
foreach ($node in $metadata.resolve.nodes) { $nodes[$node.id] = $node }
$byId = @{}
foreach ($package in $metadata.packages) { $byId[$package.id] = $package }
$members = [System.Collections.Generic.HashSet[string]]::new([string[]]$metadata.workspace_members)
$seen = [System.Collections.Generic.HashSet[string]]::new()
$queue = [System.Collections.Generic.Queue[string]]::new()
foreach ($package in $metadata.packages | Where-Object { $_.name -in 'contomo-app', 'contomo-cli' }) {
    $queue.Enqueue($package.id)
}
while ($queue.Count -gt 0) {
    $id = $queue.Dequeue()
    if (-not $seen.Add($id)) { continue }
    foreach ($dep in $nodes[$id].deps) {
        # 개발용(시험) 의존은 빼고 일반 의존(kind가 null)과 빌드 의존만 따른다
        $used = @($dep.dep_kinds | Where-Object { $_.kind -ne 'dev' }).Count -gt 0
        if ($used) { $queue.Enqueue($dep.pkg) }
    }
}
$third = $seen | Where-Object { -not $members.Contains($_) } | ForEach-Object { $byId[$_] } |
    Sort-Object name, version
$lines = @(
    "ConTomo $version 이 쓰는 외부 크레이트",
    "",
    "이름, 판, 라이선스(SPDX 식), 저장소. 각 라이선스의 전문은 저장소에 있다.",
    "라이선스 검사는 cargo-deny로 한다(deny.toml).",
    ""
)
foreach ($p in $third) {
    $license = if ($p.license) { $p.license } else { "(라이선스 파일: $($p.license_file))" }
    $lines += "{0} {1}`t{2}`t{3}" -f $p.name, $p.version, $license, $p.repository
}
$lines | Set-Content (Join-Path $stage 'THIRD-PARTY.txt') -Encoding utf8

@(
    "ConTomo $version ($platform)",
    "",
    "contomo-app$exe  화면 프로그램. 두 번 눌러 실행한다.",
    "contomo-cli$exe  명령줄 도구. contomo-cli$exe --help 로 쓰는 법을 본다.",
    "manual.md        사용 설명서",
    "THIRD-PARTY.txt  쓴 외부 크레이트와 라이선스",
    "",
    "설치하지 않고 이 폴더에서 바로 실행한다. 네트워크가 필요 없다.",
    "한글 글꼴은 운영체제의 것을 쓴다(Windows는 맑은 고딕)."
) | Set-Content (Join-Path $stage 'README.txt') -Encoding utf8

$zip = Join-Path $OutDir "$name.zip"
if (Test-Path $zip) { Remove-Item -Force $zip }
Compress-Archive -Path $stage -DestinationPath $zip
$size = (Get-Item $zip).Length / 1MB
"{0} ({1:N1} MB, 외부 크레이트 {2}개)" -f $zip, $size, @($third).Count
