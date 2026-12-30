# Compila MicroMusic y genera target\instalador\MicroMusic-Instalador.exe
# Necesita Rust e Inno Setup 6 (winget install JRSoftware.InnoSetup).
$ErrorActionPreference = 'Stop'
$raiz = Split-Path $PSScriptRoot
$iscc = "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe", "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe" |
    Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) { throw 'Falta Inno Setup 6: winget install JRSoftware.InnoSetup' }
$cargo = if (Get-Command cargo -ErrorAction SilentlyContinue) { 'cargo' } else { "$env:USERPROFILE\.cargo\bin\cargo.exe" }

# Defender marcó por error la 0.4.0: ningún instalador sale sin que dé por bueno el programa.
# Solo analiza; no borra nada.
function Test-Defender($archivo) {
    $mp = Get-ChildItem "$env:ProgramData\Microsoft\Windows Defender\Platform\*\MpCmdRun.exe" -ErrorAction SilentlyContinue |
        Sort-Object FullName | Select-Object -Last 1 -ExpandProperty FullName
    if (-not $mp) { $mp = "$env:ProgramFiles\Windows Defender\MpCmdRun.exe" }
    if (-not (Test-Path $mp)) { throw "No encuentro Windows Defender para analizar $archivo" }
    & $mp -Scan -ScanType 3 -File $archivo -DisableRemediation | Out-Null
    if ($LASTEXITCODE) { throw "Windows Defender marca $archivo (o no pudo analizarlo). No lo publiques." }
}

Push-Location $raiz
try {
    # Si MicroMusic está abierto desde target\release, se aparta su .exe para poder crear el nuevo.
    foreach ($exe in 'target\release\micromusic.exe', 'target\release\deps\micromusic.exe') {
        $viejo = $exe -replace '\.exe$', '-anterior.exe'
        if (Test-Path $viejo) { Remove-Item $viejo -ErrorAction SilentlyContinue }
        if ((Test-Path $exe) -and -not (Test-Path $viejo)) {
            Move-Item $exe $viejo
            # Se deja una copia en su sitio: sin ella el acceso directo no lleva a nada durante la
            # compilación, y Windows ofrece borrarlo.
            Copy-Item $viejo $exe
        }
    }
    $ErrorActionPreference = 'Continue'
    # Sin esto, el .exe llevaría dentro las rutas de este PC (con el nombre de usuario).
    # La variable sustituye a .cargo\config.toml, por eso se repite crt-static.
    $env:CARGO_ENCODED_RUSTFLAGS = @(
        '-C', 'target-feature=+crt-static',
        "--remap-path-prefix=$env:USERPROFILE\.cargo=cargo",
        "--remap-path-prefix=$env:USERPROFILE\.rustup=rustup",
        "--remap-path-prefix=$raiz=micromusic"
    ) -join [char]0x1f
    & $cargo build --release
    if ($LASTEXITCODE) { throw 'Falló la compilación' }
    $texto = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes("$raiz\target\release\micromusic.exe"))
    if ($texto -match "(?i)[\\/]Users[\\/]$([regex]::Escape($env:USERNAME))\b") { throw 'El .exe contiene rutas con tu nombre de usuario' }
    Test-Defender "$raiz\target\release\micromusic.exe"
    $version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
    & $iscc /Qp "/DVersion=$version" instalador\MicroMusic.iss
    if ($LASTEXITCODE) { throw 'Falló Inno Setup' }
    Test-Defender "$raiz\target\instalador\MicroMusic-Instalador.exe"
    Get-Item target\instalador\MicroMusic-Instalador.exe | Select-Object FullName, @{ n = 'MB'; e = { [math]::Round($_.Length / 1MB, 1) } }
}
finally {
    Remove-Item Env:CARGO_ENCODED_RUSTFLAGS -ErrorAction SilentlyContinue
    Pop-Location
}
