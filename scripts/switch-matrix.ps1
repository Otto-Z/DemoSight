<#
把每个设置开关单独反转一次，各拍一次画面，看会不会崩、画面变没变、帧率多少。
  scripts\switch-matrix.ps1
对 render-settings.json、hud-settings.json、camera-settings.json 里每一个布尔开关各跑一次；
preview_texture_size 这类多个选项的每个非默认选项各跑一次。只反转那一个，其他不写、用默认值。
设置文件夹在 .demosight-local\night\switch-settings\<名字>\；结果在 .demosight-local\night\sw-<名字>\。
开始前用 shots-before 的 cache 和 demos 复制过去（-Cache shots-before）。
每个结果都和 .demosight-local\night\shots-before 比。表写到 .demosight-local\night\switch-matrix.csv。
不改真实的数据文件夹；不开窗口。
#>
if ([Console]::IsOutputRedirected) { [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false) }
$root = Split-Path $PSScriptRoot -Parent
$night = Join-Path $root '.demosight-local\night'
$baseline = 'shots-before'
$baselineDir = Join-Path $night $baseline
$settingsRoot = Join-Path $night 'switch-settings'
$compare = Join-Path $root 'target\release\examples\compare_shots.exe'
$report = Join-Path $night 'switch-matrix.csv'

# 名字, 文件名, json 内容。布尔开关都写成和默认相反；默认值见各 settings 源文件。
$variants = @(
    # render-settings.json，version 4。默认：msaa_4x=true, use_map_lightmap=true, xray_enabled=false,
    # xray_only_enemies=true, preview_texture_size=p512, show_tracers/spray_paths/grenade_trails/
    # smoke_soft/fire/impacts=true, show_standard_spray=false, five_view_layout=right_column,
    # small_view_fps=60, small_view_half_resolution=false, small_view_effects_reduced=false,
    # dead_view_behavior=gray
    @{ Name = 'render-msaa_4x'; File = 'render-settings.json'; Json = '{"version":4,"msaa_4x":false}' }
    @{ Name = 'render-use_map_lightmap'; File = 'render-settings.json'; Json = '{"version":4,"use_map_lightmap":false}' }
    @{ Name = 'render-xray_enabled'; File = 'render-settings.json'; Json = '{"version":4,"xray_enabled":true}' }
    @{ Name = 'render-xray_only_enemies'; File = 'render-settings.json'; Json = '{"version":4,"xray_only_enemies":false}' }
    @{ Name = 'render-show_tracers'; File = 'render-settings.json'; Json = '{"version":4,"show_tracers":false}' }
    @{ Name = 'render-show_spray_paths'; File = 'render-settings.json'; Json = '{"version":4,"show_spray_paths":false}' }
    @{ Name = 'render-show_standard_spray'; File = 'render-settings.json'; Json = '{"version":4,"show_standard_spray":true}' }
    @{ Name = 'render-show_grenade_trails'; File = 'render-settings.json'; Json = '{"version":4,"show_grenade_trails":false}' }
    @{ Name = 'render-show_smoke_soft'; File = 'render-settings.json'; Json = '{"version":4,"show_smoke_soft":false}' }
    @{ Name = 'render-show_fire'; File = 'render-settings.json'; Json = '{"version":4,"show_fire":false}' }
    @{ Name = 'render-show_impacts'; File = 'render-settings.json'; Json = '{"version":4,"show_impacts":false}' }
    @{ Name = 'render-small_view_half_resolution'; File = 'render-settings.json'; Json = '{"version":4,"small_view_half_resolution":true}' }
    @{ Name = 'render-small_view_effects_reduced'; File = 'render-settings.json'; Json = '{"version":4,"small_view_effects_reduced":true}' }
    @{ Name = 'render-preview_texture_size-p1024'; File = 'render-settings.json'; Json = '{"version":4,"preview_texture_size":"p1024"}' }
    @{ Name = 'render-five_view_layout-bottom_row'; File = 'render-settings.json'; Json = '{"version":4,"five_view_layout":"bottom_row"}' }
    @{ Name = 'render-small_view_fps-0'; File = 'render-settings.json'; Json = '{"version":4,"small_view_fps":0}' }
    @{ Name = 'render-small_view_fps-30'; File = 'render-settings.json'; Json = '{"version":4,"small_view_fps":30}' }
    @{ Name = 'render-dead_view_behavior-spectate_killer'; File = 'render-settings.json'; Json = '{"version":4,"dead_view_behavior":"spectate_killer"}' }

    # hud-settings.json，schema_version 1。默认全部 true，所以每个都单独写成 false。
    @{ Name = 'hud-bottom_enabled'; File = 'hud-settings.json'; Json = '{"schema_version":1,"bottom_enabled":false}' }
    @{ Name = 'hud-bottom_health'; File = 'hud-settings.json'; Json = '{"schema_version":1,"bottom_health":false}' }
    @{ Name = 'hud-bottom_armor'; File = 'hud-settings.json'; Json = '{"schema_version":1,"bottom_armor":false}' }
    @{ Name = 'hud-bottom_defuser'; File = 'hud-settings.json'; Json = '{"schema_version":1,"bottom_defuser":false}' }
    @{ Name = 'hud-bottom_weapon'; File = 'hud-settings.json'; Json = '{"schema_version":1,"bottom_weapon":false}' }
    @{ Name = 'hud-bottom_ammo'; File = 'hud-settings.json'; Json = '{"schema_version":1,"bottom_ammo":false}' }
    @{ Name = 'hud-bottom_money'; File = 'hud-settings.json'; Json = '{"schema_version":1,"bottom_money":false}' }
    @{ Name = 'hud-bottom_utility'; File = 'hud-settings.json'; Json = '{"schema_version":1,"bottom_utility":false}' }
    @{ Name = 'hud-top_enabled'; File = 'hud-settings.json'; Json = '{"schema_version":1,"top_enabled":false}' }
    @{ Name = 'hud-top_score'; File = 'hud-settings.json'; Json = '{"schema_version":1,"top_score":false}' }
    @{ Name = 'hud-top_round_timer'; File = 'hud-settings.json'; Json = '{"schema_version":1,"top_round_timer":false}' }
    @{ Name = 'hud-top_bomb'; File = 'hud-settings.json'; Json = '{"schema_version":1,"top_bomb":false}' }
    @{ Name = 'hud-top_alive'; File = 'hud-settings.json'; Json = '{"schema_version":1,"top_alive":false}' }
    @{ Name = 'hud-kill_feed_enabled'; File = 'hud-settings.json'; Json = '{"schema_version":1,"kill_feed_enabled":false}' }
    @{ Name = 'hud-scoreboard_enabled'; File = 'hud-settings.json'; Json = '{"schema_version":1,"scoreboard_enabled":false}' }
    @{ Name = 'hud-minimap_enabled'; File = 'hud-settings.json'; Json = '{"schema_version":1,"minimap_enabled":false}' }
    @{ Name = 'hud-crosshair_enabled'; File = 'hud-settings.json'; Json = '{"schema_version":1,"crosshair_enabled":false}' }

    # camera-settings.json，version 1。默认：apply_recoil=true, stretch_4_3=false。
    @{ Name = 'camera-apply_recoil'; File = 'camera-settings.json'; Json = '{"version":1,"apply_recoil":false}' }
    @{ Name = 'camera-stretch_4_3'; File = 'camera-settings.json'; Json = '{"version":1,"stretch_4_3":true}' }
)

New-Item -ItemType Directory -Force $settingsRoot | Out-Null
if (-not (Test-Path $compare)) {
    '先编译比较工具：cargo build --release -p demosight-app --example compare_shots'
    exit 2
}
$rows = @()
$started = Get-Date
foreach ($variant in $variants) {
    $name = $variant.Name
    $folder = Join-Path $settingsRoot $name
    New-Item -ItemType Directory -Force $folder | Out-Null
    [IO.File]::WriteAllText((Join-Path $folder $variant.File), $variant.Json, [Text.UTF8Encoding]::new($false))
    $result = "sw-$name"
    $resultDir = Join-Path $night $result
    $log = Join-Path $night "sw-$name.out"
    & (Join-Path $PSScriptRoot 'shots.ps1') -Name $result -Only 01,02,07,08 -Settings $folder -Cache $baseline *> $log
    $exit = $LASTEXITCODE
    $failure = ''
    $fps = ''
    $capture = Join-Path $resultDir 'capture.json'
    if (Test-Path $capture) {
        $json = Get-Content $capture -Raw -Encoding UTF8 | ConvertFrom-Json
        $failure = "$($json.failure)"
        $first = $json.scenarios | Where-Object { $_.name -like '01-*' } | Select-Object -First 1
        if ($first) { $fps = '{0:N1}' -f $first.fps }
    }
    # 哪个画面变了：把 compare_shots 的输出记下来。变体是 A，基线是 B，这样 A 里的 png 都能在 B 找到。
    $changed = ''
    $fixMax = ''
    if ($exit -eq 0 -and (Test-Path $capture)) {
        $lines = & $compare $resultDir $baselineDir 2>&1
        $parts = @()
        $fixValues = @()
        foreach ($line in $lines) {
            if ($line -match '^(\S+\.png)\s+不同像素\s+([\d.]+)%\s+平均差\s+([\d.]+)\s+最大差\s+(\d+)') {
                $file = $Matches[1]; $percent = [double]$Matches[2]
                if ($file -like 'fix-*') { $fixValues += $percent }
                if ($percent -gt 0) { $parts += ('{0} {1:N3}%' -f $file.Replace('.png', ''), $percent) }
            }
        }
        if ($fixValues.Count -gt 0) {
            $fixMax = '{0:N3}%' -f ($fixValues | Measure-Object -Maximum).Maximum
        }
        $changed = if ($parts.Count -eq 0) { '无（所有像素差 <=2）' } else { $parts -join '; ' }
    }
    $rows += [pscustomobject]@{
        开关 = $name
        退出码 = $exit
        failure = $failure
        第一个画面帧率 = $fps
        fix图最大不同像素 = $fixMax
        变了的画面 = $changed
    }
    $elapsed = [int]((Get-Date) - $started).TotalSeconds
    Write-Host ("[{0,4}s] {1,-44} exit={2} fps={3} fix={4} {5}" -f $elapsed, $name, $exit, $fps, $fixMax, $(if ($exit -ne 0) { $failure } else { $changed }))
    $rows | Export-Csv -Path $report -NoTypeInformation -Encoding UTF8
}
$rows | Format-Table -AutoSize -Wrap | Out-String -Width 300
"表在 $report，用时 $([int]((Get-Date) - $started).TotalMinutes) 分钟"
