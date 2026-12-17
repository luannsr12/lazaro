#Requires -Version 5.1
#Requires -RunAsAdministrator
<#
.SYNOPSIS
    Instala, confere, abre e desinstala o Lázaro. Feito para a máquina descartável do workflow.
.DESCRIPTION
    Instala de verdade em Arquivos de Programas e remove no fim. Se o Lázaro já estiver instalado,
    o teste para sem mexer em nada.
#>
$ErrorActionPreference = 'Stop'

# No GitHub, mostra o motivo da falha na página da execução.
trap {
    if ($env:GITHUB_ACTIONS) { Write-Host "::error title=Testar o instalador::$("$_" -replace '\r?\n', '%0A')" }
    break
}
$dist = Join-Path (Split-Path $PSScriptRoot) 'dist'
$setup = @(Get-ChildItem $dist -Filter 'Lazaro-*-instalador.exe')
if ($setup.Count -ne 1) { throw "esperava um instalador em dist\, achei $($setup.Count)" }
$versao = $setup[0].Name -replace '^Lazaro-(.+)-instalador\.exe$', '$1'
$app = Join-Path $env:ProgramFiles 'Lazaro'
$chave = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\{1E33238B-58E2-4BC5-AC3C-D54891C89F3A}_is1'
$atalho = Join-Path $env:ProgramData "Microsoft\Windows\Start Menu\Programs\L$([char]0xE1)zaro.lnk"

function Assert-That([bool]$Certo, [string]$Que) {
    if (-not $Certo) { throw "FALHOU: $Que" }
    Write-Host "ok  $Que"
}

function Invoke-Silent([string]$Exe) {
    $p = Start-Process $Exe -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART' -Wait -PassThru
    return $p.ExitCode
}

if ((Test-Path $chave) -or (Test-Path $app)) { throw 'o Lázaro já está instalado aqui; nada foi feito' }

Assert-That ((Invoke-Silent $setup[0].FullName) -eq 0) 'instala sem erro'
foreach ($exe in 'lazaro-gui.exe', 'lazaro.exe') {
    $a = (Get-FileHash "$app\$exe").Hash
    Assert-That ($a -eq (Get-FileHash "$dist\$exe").Hash) "$exe instalado é o compilado"
}
Assert-That ((Get-ItemProperty $chave).DisplayVersion -eq $versao) "aparece em Aplicativos, versão $versao"
Assert-That (Test-Path $atalho) 'atalho no menu Iniciar'
$dito = (& "$app\lazaro.exe" versao) -join ''
Assert-That ($dito.EndsWith(" $versao")) 'o comando responde com a versão certa'

Start-Process $atalho
$gui = $null
foreach ($i in 1..40) {
    Start-Sleep -Milliseconds 500
    $gui = Get-Process lazaro-gui -ErrorAction SilentlyContinue | Where-Object MainWindowHandle -ne 0
    if ($gui) { break }
}
Assert-That ($null -ne $gui) 'a janela abre pelo atalho'
Assert-That $gui.Responding 'a janela responde'
$null = $gui.Handle # guarda o código de saída
$null = $gui.CloseMainWindow()
Assert-That ($gui.WaitForExit(15000)) 'a janela fecha'
Assert-That ($gui.ExitCode -eq 0) 'sai sem erro'

Assert-That ((Invoke-Silent "$app\unins000.exe") -eq 0) 'desinstala sem erro'
foreach ($i in 1..20) {
    if (-not (Test-Path $app)) { break }
    Start-Sleep -Milliseconds 500
}
Assert-That (-not (Test-Path $app)) 'a pasta foi removida'
Assert-That (-not (Test-Path $chave)) 'saiu de Aplicativos'
Assert-That (-not (Test-Path $atalho)) 'o atalho foi removido'
