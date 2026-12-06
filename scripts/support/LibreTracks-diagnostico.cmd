<# :
@echo off
rem LibreTracks: recoge informacion de diagnostico en un .zip del Escritorio.
rem Doble clic para ejecutar. No cambia nada del sistema ni de LibreTracks.
powershell -NoProfile -ExecutionPolicy Bypass -Command "$s = [IO.File]::ReadAllText('%~f0', [Text.Encoding]::UTF8); Invoke-Expression $s"
echo.
pause
exit /b
#>

$ErrorActionPreference = 'Continue'
$stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
$work = Join-Path $env:TEMP "LibreTracks-diagnostico-$stamp"
New-Item -ItemType Directory -Force $work | Out-Null
$report = Join-Path $work 'resumen.txt'

function Add-Line([string]$text) { Add-Content -LiteralPath $report -Value $text -Encoding UTF8 }
function Add-Section([string]$title) { Add-Line ''; Add-Line "===== $title =====" }

Write-Host 'Recogiendo informacion de LibreTracks, espera unos segundos...' -ForegroundColor Cyan
Add-Line "Diagnostico LibreTracks - $(Get-Date -Format 'yyyy-MM-dd HH:mm:ss')"

# --- Sistema -----------------------------------------------------------------
Add-Section 'Sistema'
try {
    $os = Get-CimInstance Win32_OperatingSystem
    Add-Line "Windows: $($os.Caption) $($os.Version) (build $($os.BuildNumber)) $($os.OSArchitecture)"
    Add-Line ("RAM total: {0:N1} GB, libre: {1:N1} GB" -f ($os.TotalVisibleMemorySize / 1MB), ($os.FreePhysicalMemory / 1MB))
} catch { Add-Line "Windows: error $_" }
try {
    foreach ($cpu in Get-CimInstance Win32_Processor) {
        Add-Line "CPU: $($cpu.Name.Trim()) | nucleos $($cpu.NumberOfCores) | hilos $($cpu.NumberOfLogicalProcessors)"
    }
} catch { Add-Line "CPU: error $_" }
try {
    foreach ($gpu in Get-CimInstance Win32_VideoController) {
        Add-Line "GPU: $($gpu.Name) | driver $($gpu.DriverVersion)"
    }
} catch {}
try {
    foreach ($d in Get-CimInstance Win32_LogicalDisk -Filter 'DriveType=3') {
        Add-Line ("Disco {0} libre {1:N1} GB de {2:N1} GB" -f $d.DeviceID, ($d.FreeSpace / 1GB), ($d.Size / 1GB))
    }
} catch {}
$profileAscii = ($env:USERPROFILE -match '^[\x20-\x7E]+$')
Add-Line "Perfil de usuario solo ASCII: $profileAscii"

# --- Instrucciones de la CPU (Whisper necesita AVX, AVX2, FMA y F16C) --------
Add-Section 'Instrucciones de la CPU'
try {
    Add-Type -Namespace LtDiag -Name Cpu -MemberDefinition '[DllImport("kernel32.dll")] public static extern bool IsProcessorFeaturePresent(uint feature);' -ErrorAction Stop
    $features = [ordered]@{ 'SSE4.1' = 37; 'SSE4.2' = 38; 'AVX' = 39; 'AVX2' = 40; 'AVX-512F' = 41 }
    foreach ($name in $features.Keys) {
        $has = [LtDiag.Cpu]::IsProcessorFeaturePresent($features[$name])
        Add-Line ("{0,-9} {1}" -f $name, $(if ($has) { 'SI' } else { 'NO' }))
    }
    if (-not [LtDiag.Cpu]::IsProcessorFeaturePresent(40)) {
        Add-Line '>>> Esta CPU NO tiene AVX2: el reconocimiento de voz de "Analizar cancion" no puede ejecutarse en ella.'
        Write-Host 'Aviso: esta CPU no tiene AVX2.' -ForegroundColor Yellow
    }
} catch { Add-Line "No se pudo consultar: $_" }

# --- LibreTracks instalado ---------------------------------------------------
Add-Section 'LibreTracks instalado'
$uninstall = @(
    'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*',
    'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*',
    'HKLM:\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*'
)
$found = $false
foreach ($key in $uninstall) {
    Get-ItemProperty $key -ErrorAction SilentlyContinue | Where-Object { $_.DisplayName -like '*LibreTracks*' } | ForEach-Object {
        $found = $true
        Add-Line "$($_.DisplayName) $($_.DisplayVersion) | $($_.InstallLocation)"
        $dir = "$($_.InstallLocation)".Trim([char]34)
        if ($dir) {
            $exe = Get-ChildItem -LiteralPath $dir -Filter '*.exe' -ErrorAction SilentlyContinue | Where-Object { $_.Name -notlike 'uninstall*' } | Select-Object -First 1
            if ($exe) { Add-Line "Ejecutable: $($exe.FullName) | version $($exe.VersionInfo.ProductVersion) | $($exe.LastWriteTime)" }
        }
    }
}
if (-not $found) { Add-Line 'No aparece en Programas instalados.' }
Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.ProcessName -like '*libretracks*' } | ForEach-Object {
    Add-Line "En ejecucion ahora: $($_.ProcessName) (PID $($_.Id))"
}

# --- Registros de LibreTracks -----------------------------------------------
Add-Section 'Registros de LibreTracks'
$appData = Join-Path $env:APPDATA 'com.libretracks.desktop'
$localApp = Join-Path $env:LOCALAPPDATA 'com.libretracks.desktop'
$logs = Join-Path $appData 'logs'
$dest = Join-Path $work 'logs'
New-Item -ItemType Directory -Force $dest | Out-Null

if (Test-Path -LiteralPath $logs) {
    Get-ChildItem -LiteralPath $logs -File -ErrorAction SilentlyContinue | ForEach-Object {
        Copy-Item -LiteralPath $_.FullName -Destination $dest -ErrorAction SilentlyContinue
        Add-Line "Copiado: logs\$($_.Name) ($([math]::Round($_.Length / 1KB)) KB)"
    }
    $crashes = Join-Path $logs 'crashes'
    if (Test-Path -LiteralPath $crashes) {
        $crashDest = Join-Path $dest 'crashes'
        New-Item -ItemType Directory -Force $crashDest | Out-Null
        $all = Get-ChildItem -LiteralPath $crashes -File -ErrorAction SilentlyContinue | Sort-Object LastWriteTime -Descending
        # Todos los .txt (pequenos) y solo los 3 .dmp mas recientes.
        $all | Where-Object { $_.Extension -eq '.txt' } | ForEach-Object { Copy-Item -LiteralPath $_.FullName -Destination $crashDest }
        $all | Where-Object { $_.Extension -eq '.dmp' } | Select-Object -First 3 | ForEach-Object { Copy-Item -LiteralPath $_.FullName -Destination $crashDest }
        Add-Line "Informes de cierre: $(@($all | Where-Object { $_.Extension -eq '.txt' }).Count)"
    } else {
        Add-Line 'No hay carpeta de informes de cierre (logs\crashes).'
    }
} else {
    Add-Line "No existe $logs"
}

# Registro del motor de audio: solo los ultimos 2 MB.
$engineLog = Join-Path $env:LOCALAPPDATA 'LibreTracks\lt_audio_debug.log'
if (Test-Path -LiteralPath $engineLog) {
    try {
        $fs = [IO.File]::Open($engineLog, 'Open', 'Read', 'ReadWrite')
        $take = [Math]::Min($fs.Length, 2MB)
        $null = $fs.Seek(-$take, 'End')
        $buf = New-Object byte[] $take
        $null = $fs.Read($buf, 0, $take)
        $fs.Close()
        [IO.File]::WriteAllBytes((Join-Path $dest 'lt_audio_debug.tail.log'), $buf)
        Add-Line "Copiado: final del registro del motor ($([math]::Round($take / 1KB)) KB)"
    } catch { Add-Line "Registro del motor: error $_" }
}

# Modelo de voz descargado (un modelo incompleto tambien podria fallar).
$models = Join-Path $localApp 'models'
if (Test-Path -LiteralPath $models) {
    Get-ChildItem -LiteralPath $models -File -ErrorAction SilentlyContinue | ForEach-Object {
        Add-Line "Modelo: $($_.Name) $($_.Length) bytes $($_.LastWriteTime)"
    }
} else {
    Add-Line 'Modelo de voz: no descargado.'
}

# --- Registro de eventos de Windows (ultimos 30 dias) ------------------------
Add-Section 'Eventos de Windows (cierres de LibreTracks, 30 dias)'
try {
    $events = Get-WinEvent -FilterHashtable @{
        LogName = 'Application'
        ProviderName = 'Application Error', 'Windows Error Reporting', 'Application Hang'
        StartTime = (Get-Date).AddDays(-30)
    } -ErrorAction Stop | Where-Object { $_.Message -match 'libretracks' } | Select-Object -First 20
    if ($events) {
        foreach ($e in $events) {
            Add-Line "--- $($e.TimeCreated) | $($e.ProviderName) | Id $($e.Id)"
            Add-Line $e.Message
        }
    } else { Add-Line 'Ninguno.' }
} catch { Add-Line "Ninguno o sin acceso ($($_.Exception.Message))" }

# Informes de Windows Error Reporting.
$werDest = Join-Path $work 'wer'
foreach ($root in @("$env:LOCALAPPDATA\Microsoft\Windows\WER\ReportArchive", "$env:LOCALAPPDATA\Microsoft\Windows\WER\ReportQueue",
                    "$env:ProgramData\Microsoft\Windows\WER\ReportArchive", "$env:ProgramData\Microsoft\Windows\WER\ReportQueue")) {
    Get-ChildItem -LiteralPath $root -Directory -ErrorAction SilentlyContinue | Where-Object { $_.Name -match 'libretracks' } |
        Sort-Object LastWriteTime -Descending | Select-Object -First 5 | ForEach-Object {
            $target = Join-Path $werDest $_.Name
            New-Item -ItemType Directory -Force $target | Out-Null
            Get-ChildItem -LiteralPath $_.FullName -File -Filter '*.wer' -ErrorAction SilentlyContinue | Copy-Item -Destination $target
        }
}

# --- Empaquetar ------------------------------------------------------------
$desktop = [Environment]::GetFolderPath('Desktop')
$zip = Join-Path $desktop "LibreTracks-diagnostico-$stamp.zip"
try {
    Compress-Archive -Path (Join-Path $work '*') -DestinationPath $zip -Force -ErrorAction Stop
    Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
    Write-Host ''
    Write-Host "Listo. Archivo creado en el Escritorio:" -ForegroundColor Green
    Write-Host "  $zip" -ForegroundColor Green
    Write-Host 'Envialo por mensaje privado a LibreTracks.'
    Start-Process explorer.exe "/select,`"$zip`""
} catch {
    Write-Host "No se pudo crear el zip: $_" -ForegroundColor Red
    Write-Host "Los archivos estan en: $work"
    Start-Process explorer.exe "`"$work`""
}
