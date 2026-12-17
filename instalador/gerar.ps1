#Requires -Version 5.1
<#
.SYNOPSIS
    Compila o Lázaro e gera o instalador, a versão portátil e as somas SHA-256 em dist\.
.DESCRIPTION
    Precisa do Rust (MSVC) e do Inno Setup 6.3 ou mais novo:
        winget install JRSoftware.InnoSetup
.PARAMETER SemCompilar
    Usa os executáveis que já estão em dist\.
#>
param([switch]$SemCompilar)

$ErrorActionPreference = 'Stop'

# No GitHub, mostra o motivo da falha na página da execução.
trap {
    if ($env:GITHUB_ACTIONS) { Write-Host "::error title=Gerar o instalador::$("$_" -replace '\r?\n', '%0A')" }
    break
}
$raiz = Split-Path $PSScriptRoot
$dist = Join-Path $raiz 'dist'

function Get-Iscc {
    $cmd = Get-Command ISCC.exe -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    $bases = ${env:ProgramFiles(x86)}, $env:ProgramFiles, "$env:LOCALAPPDATA\Programs"
    foreach ($b in $bases) {
        $achado = Get-ChildItem "$b\Inno Setup *\ISCC.exe" -ErrorAction SilentlyContinue |
            Select-Object -Last 1
        if ($achado) { return $achado.FullName }
    }
    throw 'Inno Setup não encontrado. Instale com: winget install JRSoftware.InnoSetup'
}

Push-Location $raiz
try {
    $iscc = Get-Iscc
    $meta = cargo metadata --no-deps --format-version 1 --locked | ConvertFrom-Json
    if ($LASTEXITCODE) { throw 'cargo metadata falhou' }
    $versao = ($meta.packages | Where-Object name -eq 'lazaro-gui').version
    New-Item -ItemType Directory -Force $dist | Out-Null

    if (-not $SemCompilar) {
        cargo build --release --locked -p lazaro-gui -p lazaro-cli
        if ($LASTEXITCODE) { throw 'a compilação falhou' }
        foreach ($exe in 'lazaro-gui.exe', 'lazaro.exe') {
            Copy-Item (Join-Path $meta.target_directory "release\$exe") $dist -Force
        }
    }

    # Um Windows limpo não tem o runtime do Visual C++: ele precisa estar dentro do executável.
    foreach ($exe in 'lazaro-gui.exe', 'lazaro.exe') {
        $bytes = [IO.File]::ReadAllBytes((Join-Path $dist $exe))
        if ([Text.Encoding]::ASCII.GetString($bytes) -match '(?i)vcruntime\d+\.dll') {
            throw "$exe depende do runtime do Visual C++. Confira .cargo\config.toml"
        }
    }

    # Padrões completos: para o Windows, "Lazaro-*" também é o lazaro-gui.exe.
    Remove-Item "$dist\Lazaro-*-instalador.exe", "$dist\Lazaro-*-portatil.zip", "$dist\SHA256SUMS.txt" `
        -ErrorAction SilentlyContinue

    $saida = & $iscc /Qp "/DVersao=$versao" "/DOrigem=$dist" "/DSaida=$dist" `
        "$PSScriptRoot\lazaro.iss" 2>&1 | ForEach-Object { "$_" }
    if ($LASTEXITCODE) { throw "o Inno Setup falhou:`n$($saida -join "`n")" }

    $portatil = Join-Path $dist "Lazaro-$versao-portatil.zip"
    Compress-Archive -DestinationPath $portatil -Path @(
        "$dist\lazaro-gui.exe", "$dist\lazaro.exe", "$PSScriptRoot\LEIA-ME.txt",
        "$raiz\LICENSE")

    $somas = Get-Item "$dist\Lazaro-$versao-instalador.exe", $portatil | ForEach-Object {
        '{0}  {1}' -f (Get-FileHash $_.FullName -Algorithm SHA256).Hash.ToLower(), $_.Name
    }
    [IO.File]::WriteAllText("$dist\SHA256SUMS.txt", ($somas -join "`n") + "`n")

    Get-ChildItem $dist | Select-Object Name, Length | Format-Table -AutoSize
}
finally { Pop-Location }
