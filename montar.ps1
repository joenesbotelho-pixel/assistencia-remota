# Baixa o que falta, compila e gera o instalador em dist.
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
$tar = "$env:SystemRoot\System32\tar.exe"
New-Item -ItemType Directory -Force runtime | Out-Null
function Baixar($url, $sha, $destino) {
    curl.exe -fL -o runtime\baixado.zip $url
    if ($LASTEXITCODE) { throw "Nao consegui baixar $url" }
    if ((Get-FileHash runtime\baixado.zip).Hash -ne $sha) { throw "O arquivo nao confere: $url" }
    New-Item -ItemType Directory -Force $destino | Out-Null
    & $tar -xf runtime\baixado.zip -C $destino
    if ($LASTEXITCODE) { throw 'Nao consegui abrir o arquivo baixado.' }
    Remove-Item runtime\baixado.zip
}
if (!(Test-Path runtime\ffmpeg\bin\avcodec-63.dll)) {
    Baixar 'https://github.com/GyanD/codexffmpeg/releases/download/9.1/ffmpeg-9.1-full_build-shared.zip' 'D010A19B78D5EAE62DCA8D4C7F195ACD56DAE8ED6FB85F72821EDD9437DA2898' runtime\ff
    Move-Item (Get-ChildItem runtime\ff -Directory | Select-Object -First 1).FullName runtime\ffmpeg
    Remove-Item runtime\ff
}
if (!(Test-Path runtime\libclang)) {
    # So para compilar; nao vai no programa.
    pip download libclang==18.1.1 --no-deps --only-binary=:all: -d runtime\whl
    if ($LASTEXITCODE) { throw 'Nao consegui baixar a libclang (precisa do Python).' }
    New-Item -ItemType Directory -Force runtime\libclang | Out-Null
    & $tar -xf (Get-ChildItem runtime\whl\*.whl | Select-Object -First 1).FullName -C runtime\libclang
    Remove-Item runtime\whl -Recurse
}
cargo build --release
if ($LASTEXITCODE) { throw 'A compilacao falhou.' }
# Fora de dist, para um programa aberto de la nao travar a montagem.
$out = 'target\pacote'
if (Test-Path $out) { Remove-Item $out -Recurse }
New-Item -ItemType Directory -Force "$out\licencas", dist | Out-Null
Copy-Item target\release\AssistenciaRemota.exe $out
foreach ($f in 'avcodec-63', 'avutil-61', 'swresample-7') { Copy-Item "runtime\ffmpeg\bin\$f.dll" $out }
Copy-Item runtime\ffmpeg\LICENSE "$out\licencas\FFmpeg.txt"
Copy-Item assets\*.txt "$out\licencas"
Copy-Item LICENSE "$out\licencas\AssistenciaRemota.txt"

# Instalador
$nsis = 'runtime\nsis-3.13\makensis.exe'
if (!(Test-Path $nsis)) {
    curl.exe -fL -o runtime\nsis.zip 'https://github.com/tauri-apps/binary-releases/releases/download/nsis-3.13/nsis-3.13.zip'
    if ((Get-FileHash runtime\nsis.zip -Algorithm SHA1).Hash -ne 'DB14F8AF2EA346B786C6AE19343F61AAF5E09B8E') { throw 'O arquivo do NSIS nao confere.' }
    & $tar -xf runtime\nsis.zip -C runtime
    Remove-Item runtime\nsis.zip
}
$v = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
$setup = "$PSScriptRoot\dist\Instalar-AssistenciaRemota-$v.exe"
& $nsis /V2 /INPUTCHARSET UTF8 "/DVERSAO=$v" "/DSAIDA=$setup" instalador.nsi
if ($LASTEXITCODE) { throw 'O instalador falhou.' }
Write-Host "Pronto: $setup"
