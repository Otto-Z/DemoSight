<#
检查代码：格式、clippy、测试。
  scripts\check.ps1                         全部（大检查）
  scripts\check.ps1 -Package demosight-app  只查一个包（小检查，会顺手排好格式）
测试用的数据文件夹是 .demosight-local\night\testdata，不是你电脑上播放器真实的数据文件夹。
完整输出在 .demosight-local\night\check-latest.txt。全部通过时退出码是 0。
#>
param([string]$Package)

# 输出被别的程序接走时用 UTF-8，免得中文变成乱码。
if ([Console]::IsOutputRedirected) { [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false) }
$root = Split-Path $PSScriptRoot -Parent
$night = Join-Path $root '.demosight-local\night'
$log = Join-Path $night 'check-latest.txt'
$realLocal = $env:LOCALAPPDATA
$realDirs = @(
    (Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'DemoSight'),
    (Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'OttoDemoCs2')
)

# 真实文件夹里不能丢的东西：设置、笔记、历史。缓存很大，也能重建，不查。
function Get-RealFiles {
    $files = @()
    foreach ($real in $realDirs) {
        $files += @(Get-ChildItem $real -File -ErrorAction SilentlyContinue)
        foreach ($name in 'notes', 'history') {
            $files += @(Get-ChildItem (Join-Path $real $name) -File -Recurse -ErrorAction SilentlyContinue)
        }
    }
    ($files | Sort-Object FullName | ForEach-Object {
        "$($_.FullName)|$($_.LastWriteTimeUtc.Ticks)|$((Get-FileHash $_.FullName).Hash)"
    }) -join "`n"
}

if (Get-Process cs2 -ErrorAction SilentlyContinue) { 'CS2 正在运行，没有开始检查。'; exit 9 }
New-Item -ItemType Directory -Force (Join-Path $night 'testdata') | Out-Null
Set-Content $log "check $Package $(Get-Date -Format s)" -Encoding UTF8
$failed = @()

function Invoke-Step([string]$name, [string]$arguments) {
    $from = @(Get-Content $log -Encoding UTF8).Count
    $watch = [Diagnostics.Stopwatch]::StartNew()
    cmd /c "cargo $arguments >> `"$log`" 2>&1"
    $code = $LASTEXITCODE
    "{0}: {1}，{2} 秒" -f $name, $(if ($code) { "失败（退出码 $code）" } else { '通过' }), [int]$watch.Elapsed.TotalSeconds
    if ($code) {
        $script:failed += $name
        Get-Content $log -Encoding UTF8 | Select-Object -Skip $from |
            Select-String '^error|^warning: unused|FAILED|panicked at|^Diff in' | Select-Object -First 30 | ForEach-Object { "    $($_.Line)" }
    }
}

$before = Get-RealFiles
Push-Location $root
try {
    $env:LOCALAPPDATA = Join-Path $night 'testdata'
    if ($Package) {
        Invoke-Step '格式' 'fmt --all'
        Invoke-Step 'clippy' "clippy -p $Package --all-targets --locked -- -D warnings"
        Invoke-Step '测试' "test -p $Package --locked --no-fail-fast"
    } else {
        Invoke-Step '格式' 'fmt --all --check'
        Invoke-Step 'clippy' 'clippy --workspace --all-targets --locked -- -D warnings'
        Invoke-Step '测试' 'test --workspace --locked --no-fail-fast'
    }
} finally {
    $env:LOCALAPPDATA = $realLocal
    Pop-Location
}

$passed = 0; $bad = 0; $ignored = 0
Select-String -Path $log -Encoding UTF8 -Pattern 'test result: \w+\. (\d+) passed; (\d+) failed; (\d+) ignored' | ForEach-Object {
    $n = $_.Matches[0].Groups
    $passed += [int]$n[1].Value; $bad += [int]$n[2].Value; $ignored += [int]$n[3].Value
}
"测试数量：通过 $passed，失败 $bad，忽略 $ignored"
if ((Get-RealFiles) -ne $before) {
    '严重：检查期间，播放器真实的数据文件夹变了。停下来，写进记录，不要再跑测试。'
    $failed += '真实数据文件夹'
}
if ($failed) { "没有通过：$($failed -join '、')。完整输出：$log"; exit 1 }
'全部通过。'
exit 0
