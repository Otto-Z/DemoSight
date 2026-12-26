<#
不开窗口，画出播放器的画面并量帧率。结果在 .demosight-local\night\<Name>\：每个画面一张 png，数字在 capture.json。
  scripts\shots.ps1 -Name shots-before
  scripts\shots.ps1 -Name xray -Only 01,02,07 -Settings .demosight-local\night\xray-settings
-Only      只画这些编号开头的画面。14 要和 13 一起画。
01 到 08 拍的时候录像在播放，两次之间人物位置会差一点。demo21 另外有 10 张 fix-*.png，
是停在固定时刻拍的（见 scripts\scenes-demo21.txt），比较“画面有没有变”要用这 10 张。
-Settings  一个文件夹，里面的 json 会当作播放器的设置，例如 render-settings.json。
-Cache     另一个结果文件夹（里面要有 data\DemoSight\cache 和 demos）。开始前把这两个文件夹
           复制到这次的数据文件夹，省得每次重新读录像、建地图缓存。不同 preview_texture_size
           的地图缓存不通用，程序会自己重建。
数据文件夹在结果文件夹里面，不会碰到你电脑上播放器真实的设置。每次用一个新的 Name。
#>
param(
    [Parameter(Mandatory = $true)][string]$Name,
    [string]$Demo = 'demo21',
    [string]$Size = '1920x1080',
    [string[]]$Only = @(),
    [string]$Settings,
    [string]$Cache
)

# 输出被别的程序接走时用 UTF-8，免得中文变成乱码。
if ([Console]::IsOutputRedirected) { [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false) }
$root = Split-Path $PSScriptRoot -Parent
# PowerShell 把 01,02 当成数字 1 和 2，这里补回两位。
$Only = @($Only -split ',' | Where-Object { $_ } | ForEach-Object { $_.Trim().PadLeft(2, '0') })
$out = Join-Path $root ".demosight-local\night\$Name"
$data = Join-Path $out 'data\DemoSight'
$demoFile = Join-Path $env:USERPROFILE "DemoSightSamples\$Demo.dem"
if (-not (Test-Path $demoFile)) {
    $legacyDemo = Join-Path $env:USERPROFILE "OttoSamples\$Demo.dem"
    if (Test-Path $legacyDemo) { $demoFile = $legacyDemo }
}
if (Get-Process cs2 -ErrorAction SilentlyContinue) { 'CS2 正在运行，没有开始。'; exit 9 }
if (-not (Test-Path $demoFile)) { "没有这个录像：$demoFile"; exit 2 }
if (Test-Path (Join-Path $out 'capture.json')) { "已经有结果了，换一个 Name：$out"; exit 2 }
New-Item -ItemType Directory -Force $data | Out-Null
if ($Settings) { Copy-Item (Join-Path $Settings '*.json') $data }
if ($Cache) {
    $source = Join-Path $root ".demosight-local\night\$Cache\data\DemoSight"
    foreach ($folder in 'cache', 'demos') {
        if (Test-Path (Join-Path $source $folder)) {
            Copy-Item (Join-Path $source $folder) $data -Recurse
        } else {
            "没有可以复制的 $folder：$source，这次会重新建。"
        }
    }
}

$old = @{}
foreach ($key in 'LOCALAPPDATA', 'DEMOSIGHT_CAPTURE_DIR', 'DEMOSIGHT_CAPTURE_ONLY', 'DEMOSIGHT_CAPTURE_SCENES') { $old[$key] = [Environment]::GetEnvironmentVariable($key) }
Push-Location $root
try {
    $env:DEMOSIGHT_CAPTURE_DIR = $out
    $env:LOCALAPPDATA = Join-Path $out 'data'
    $env:DEMOSIGHT_CAPTURE_ONLY = $Only -join ','
    $scenes = Join-Path $PSScriptRoot "scenes-$Demo.txt"
    $env:DEMOSIGHT_CAPTURE_SCENES = $(if (Test-Path $scenes) { $scenes } else { '' })
    cmd /c "cargo run --release --locked -p demosight-app --example screens -- `"$demoFile`" $Size > `"$out\run.log`" 2>&1"
    $code = $LASTEXITCODE
} finally {
    foreach ($key in $old.Keys) { [Environment]::SetEnvironmentVariable($key, $old[$key]) }
    Pop-Location
}

if ($code -or -not (Test-Path (Join-Path $out 'capture.json'))) {
    "失败，退出码 $code。最后几行："
    Get-Content (Join-Path $out 'run.log') -Encoding UTF8 -Tail 20
    exit 1
}
$report = Get-Content (Join-Path $out 'capture.json') -Raw -Encoding UTF8 | ConvertFrom-Json
"录像载入 $($report.demo_load_ms) 毫秒，地图载入 $($report.map_load_ms) 毫秒。"
$report.scenarios | ForEach-Object { '{0,-28} {1,6:N0} 帧/秒   最慢 1% {2:N1} 毫秒' -f $_.name, $_.fps, $_.worst_one_percent_ms }
$crashes = @(Get-ChildItem $data -Recurse -Filter 'crash-*' -ErrorAction SilentlyContinue)
if ($report.failure -or $crashes) { "有错误：$($report.failure) $($crashes.FullName -join ' ')"; exit 1 }
"图片在 $out"
exit 0
