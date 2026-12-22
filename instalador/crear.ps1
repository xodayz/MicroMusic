# Compila MicroMusic y genera target\instalador\MicroMusic-Instalador.exe
# Necesita Rust e Inno Setup 6 (winget install JRSoftware.InnoSetup).
$ErrorActionPreference = 'Stop'
$raiz = Split-Path $PSScriptRoot
$iscc = "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe", "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe" |
    Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) { throw 'Falta Inno Setup 6: winget install JRSoftware.InnoSetup' }
$cargo = if (Get-Command cargo -ErrorAction SilentlyContinue) { 'cargo' } else { "$env:USERPROFILE\.cargo\bin\cargo.exe" }

Push-Location $raiz
try {
    # Si MicroMusic está abierto desde target\release, se aparta su .exe para poder crear el nuevo.
    foreach ($exe in 'target\release\micromusic.exe', 'target\release\deps\micromusic.exe') {
        $viejo = $exe -replace '\.exe$', '-anterior.exe'
        if (Test-Path $viejo) { Remove-Item $viejo -ErrorAction SilentlyContinue }
        if ((Test-Path $exe) -and -not (Test-Path $viejo)) { Move-Item $exe $viejo }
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
    $version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
    & $iscc /Qp "/DVersion=$version" instalador\MicroMusic.iss
    if ($LASTEXITCODE) { throw 'Falló Inno Setup' }
    Get-Item target\instalador\MicroMusic-Instalador.exe | Select-Object FullName, @{ n = 'MB'; e = { [math]::Round($_.Length / 1MB, 1) } }
}
finally {
    Remove-Item Env:CARGO_ENCODED_RUSTFLAGS -ErrorAction SilentlyContinue
    Pop-Location
}
