# Baixa o que falta, compila e monta a pasta pronta em dist\AssistenciaRemota.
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
$out = 'dist\AssistenciaRemota'
New-Item -ItemType Directory -Force "$out\licencas" | Out-Null
Copy-Item target\release\AssistenciaRemota.exe $out
foreach ($f in 'avcodec-63', 'avutil-61', 'swresample-7') { Copy-Item "runtime\ffmpeg\bin\$f.dll" $out }
Copy-Item runtime\ffmpeg\LICENSE "$out\licencas\FFmpeg.txt"
Copy-Item assets\*.txt "$out\licencas"
Compress-Archive $out dist\AssistenciaRemota.zip -Force
Write-Host "Pronto: $out e dist\AssistenciaRemota.zip"
