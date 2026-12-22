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
    & $cargo build --release
    if ($LASTEXITCODE) { throw 'Falló la compilación' }
    $version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
    & $iscc /Qp "/DVersion=$version" instalador\MicroMusic.iss
    if ($LASTEXITCODE) { throw 'Falló Inno Setup' }
    Get-Item target\instalador\MicroMusic-Instalador.exe | Select-Object FullName, @{ n = 'MB'; e = { [math]::Round($_.Length / 1MB, 1) } }
}
finally { Pop-Location }
