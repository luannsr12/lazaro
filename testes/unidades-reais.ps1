#Requires -Version 5.1
#Requires -RunAsAdministrator
<#
.SYNOPSIS
    Apaga e recupera arquivos em unidades formatadas pelo próprio Windows.
.DESCRIPTION
    Cria discos virtuais (VHD) em NTFS, FAT32 e exFAT, grava arquivos, apaga, recupera com o
    Lázaro e compara o SHA-256. Só mexe nos discos que ele mesmo cria, e os remove no fim.

    Feito para a máquina descartável do workflow. Num computador de verdade também funciona, mas
    grava cerca de 1 GB na pasta temporária: não rode se estiver tentando recuperar algo dali.
.PARAMETER Lazaro
    O executável da linha de comando.
.PARAMETER Sistema
    Analisa também a unidade do Windows (só leitura).
#>
param(
    [string]$Lazaro = (Join-Path (Split-Path $PSScriptRoot) 'dist\lazaro.exe'),
    [switch]$Sistema
)

$ErrorActionPreference = 'Stop'

# No GitHub, mostra o motivo da falha na página da execução.
trap {
    if ($env:GITHUB_ACTIONS) { Write-Host "::error title=Unidades reais::$("$_" -replace '\r?\n', '%0A')" }
    break
}
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$Lazaro = (Resolve-Path $Lazaro).Path
$amostras = Join-Path (Split-Path $PSScriptRoot) 'crates\lazaro-carve\tests\amostras'
$pasta = Join-Path $env:TEMP "lazaro-unidades-$PID"
$falhas = 0

function Write-Result([bool]$Certo, [string]$Que) {
    if ($Certo) { Write-Host "ok      $Que" }
    else {
        $script:falhas++
        Write-Host "FALHOU  $Que"
    }
    if ($env:GITHUB_ACTIONS) {
        $nivel = if ($Certo) { 'notice' } else { 'error' }
        Write-Host "::$nivel title=Unidades reais::$Que"
    }
}

function Invoke-Diskpart([string[]]$Linhas) {
    $roteiro = Join-Path $pasta 'diskpart.txt'
    Set-Content $roteiro $Linhas -Encoding Ascii
    $saida = diskpart /s $roteiro
    if ($LASTEXITCODE) { throw "diskpart falhou:`n$($saida -join "`n")" }
}

function New-Unit([string]$Formato, [int]$Mega) {
    $usadas = [IO.DriveInfo]::GetDrives().Name.Substring(0, 1)
    $letra = 'TUVWXYRSQP'.ToCharArray() | Where-Object { "$_" -notin $usadas } | Select-Object -First 1
    $vhd = Join-Path $pasta "$Formato-$Mega.vhd"
    # VHD fixo: não repassa TRIM, como um HD ou um pendrive.
    Invoke-Diskpart "create vdisk file=`"$vhd`" maximum=$Mega type=fixed", 'attach vdisk',
        'create partition primary', "format fs=$Formato quick label=LAZARO", "assign letter=$letra"
    return [pscustomobject]@{ Letra = "$letra"; Raiz = "${letra}:\"; Vhd = $vhd; Formato = $Formato }
}

# Limpeza: um erro aqui não pode esconder o resultado do teste.
function Remove-Unit($U) {
    try {
        Dismount-DiskImage -ImagePath $U.Vhd | Out-Null
        Remove-Item $U.Vhd -Force
    }
    catch { Write-Host "  (não desmontou $($U.Vhd): $_)" }
}

# Um erro num caso não impede os outros.
function Invoke-Case([string]$Nome, [scriptblock]$Caso) {
    try { & $Caso }
    catch { Write-Result $false "${Nome}: $("$_" -replace '\s+', ' ') ($($_.InvocationInfo.ScriptLineNumber))" }
}

# Pseudoaleatório com semente fixa: o conteúdo é sempre o mesmo e não se parece com nenhum formato.
function New-Noise([string]$Caminho, [int]$Mega, [int]$Semente) {
    $r = [Random]::new($Semente)
    $b = [byte[]]::new(1MB)
    $f = [IO.File]::Create($Caminho)
    try { foreach ($i in 1..$Mega) { $r.NextBytes($b); $f.Write($b, 0, $b.Length) } }
    finally { $f.Dispose() }
}

function Get-Hashes([string]$De) {
    $h = @{}
    Get-ChildItem $De -Recurse -File -ErrorAction SilentlyContinue | ForEach-Object {
        $h[(Get-FileHash $_.FullName).Hash] = $_.FullName.Substring($De.Length)
    }
    return $h
}

function Invoke-Lazaro([string[]]$Argumentos) {
    $saida = & $Lazaro @Argumentos 2>&1 | ForEach-Object { "$_" }
    Write-Host "  > lazaro $($Argumentos -join ' ')"
    $saida | Select-Object -Last 14 | ForEach-Object { Write-Host "    $_" }
    return [pscustomobject]@{ Codigo = $LASTEXITCODE; Texto = $saida -join "`n" }
}

function Test-Recovered([string]$Caso, $Esperado, [string]$Saida) {
    $achados = Get-Hashes $Saida
    $faltam = @($Esperado.Keys | Where-Object { -not $achados.ContainsKey($_) } |
            ForEach-Object { $Esperado[$_] })
    $ok = $Esperado.Count - $faltam.Count
    $texto = "${Caso}: $ok de $($Esperado.Count) idênticos"
    if ($faltam) { $texto += ". Faltam: $($faltam -join '; ')" }
    Write-Result (-not $faltam) $texto
}

function Test-Filesystem([string]$Formato) {
    Write-Host "`n=== $Formato"
    $u = New-Unit $Formato 200
    try {
        $fotos = (New-Item -ItemType Directory "$($u.Raiz)Fotos\Férias na praia").FullName
        $outros = (New-Item -ItemType Directory "$($u.Raiz)Outros arquivos").FullName
        Copy-Item "$amostras\base.jpg" "$fotos\praia com a família.jpg"
        Copy-Item "$amostras\prog.jpg" "$fotos\praia 2.jpg"
        Copy-Item "$amostras\som.flac" "$outros\gravação.flac"
        Copy-Item "$amostras\som.m4a" "$outros\entrevista.m4a"
        Set-Content "$outros\anotação curta.txt" 'Cabe dentro do próprio registro.' -Encoding Ascii
        New-Noise "$outros\arquivo grande.bin" 40 7
        $tudo = Get-Hashes $u.Raiz
        Write-VolumeCache -DriveLetter $u.Letra

        Remove-Item "$($u.Raiz)Fotos", "$($u.Raiz)Outros arquivos" -Recurse -Force
        Write-VolumeCache -DriveLetter $u.Letra

        $mesma = Invoke-Lazaro 'recuperar', "$($u.Letra):", '--min', '1', '--sim', '--para', "$($u.Raiz)salvos"
        Write-Result ($mesma.Codigo -ne 0 -and -not (Test-Path "$($u.Raiz)salvos")) `
            "${Formato}: recusa gravar na própria unidade sem permissão"

        $s = Join-Path $pasta "$Formato-rapida"
        $null = Invoke-Lazaro 'recuperar', "$($u.Letra):", '--min', '1', '--sim', '--solto', '--para', $s
        Test-Recovered "$Formato, análise rápida" $tudo $s

        # Formatada por cima: só resta procurar pelo conteúdo.
        Format-Volume -DriveLetter $u.Letra -FileSystem $Formato -Force | Out-Null
        Write-VolumeCache -DriveLetter $u.Letra
        $midia = @{}
        $tudo.GetEnumerator() | Where-Object Value -match '\.(jpg|flac|m4a)$' |
            ForEach-Object { $midia[$_.Key] = $_.Value }
        $s = Join-Path $pasta "$Formato-profunda"
        $null = Invoke-Lazaro 'recuperar', "$($u.Letra):", '--profunda', '--min', '1', '--sim', '--solto', '--para', $s
        Test-Recovered "$Formato formatado, análise profunda" $midia $s
    }
    finally { Remove-Unit $u }
}

# Enche o disco de arquivos pequenos, apaga um sim e um não, e grava um arquivo grande nos
# buracos. O mapa dele não cabe num registro só do NTFS.
function Test-Fragmented {
    Write-Host "`n=== NTFS, arquivo em centenas de pedaços"
    $u = New-Unit 'NTFS' 300
    try {
        $b = [byte[]]::new(64KB)
        [Random]::new(3).NextBytes($b)
        $null = New-Item -ItemType Directory "$($u.Raiz)miudos"
        $n = 0
        while ([IO.DriveInfo]::new($u.Raiz).AvailableFreeSpace -gt 3MB) {
            [IO.File]::WriteAllBytes("$($u.Raiz)miudos\$n.dat", $b)
            $n++
        }
        for ($i = 0; $i -lt $n; $i += 2) { [IO.File]::Delete("$($u.Raiz)miudos\$i.dat") }
        Write-VolumeCache -DriveLetter $u.Letra
        $mega = [int][Math]::Floor($n / 2 * 64KB / 1MB * 0.8)
        $arquivo = "$($u.Raiz)vídeo longo.bin"
        New-Noise $arquivo $mega 11
        Write-VolumeCache -DriveLetter $u.Letra
        $pedacos = @(fsutil file queryextents $arquivo | Where-Object { $_ -match 'LCN' }).Count
        $esperado = @{ (Get-FileHash $arquivo).Hash = 'vídeo longo.bin' }
        [IO.File]::Delete($arquivo)
        Write-VolumeCache -DriveLetter $u.Letra

        $null = Invoke-Lazaro 'analisar', "$($u.Letra):", '--tudo', '--min', '1MB'
        $s = Join-Path $pasta 'fragmentado'
        $null = Invoke-Lazaro 'recuperar', "$($u.Letra):", '--min', '1MB', '--sim', '--solto', '--para', $s
        Test-Recovered "NTFS, $mega MB em $pedacos pedaços" $esperado $s
    }
    finally { Remove-Unit $u }
}

New-Item -ItemType Directory -Force $pasta | Out-Null
try {
    $null = Invoke-Lazaro 'unidades'
    foreach ($f in 'NTFS', 'FAT32', 'exFAT') { Invoke-Case $f { Test-Filesystem $f } }
    Invoke-Case 'NTFS em pedaços' { Test-Fragmented }
    if ($Sistema) {
        Write-Host "`n=== Unidade do Windows, só leitura"
        $t = [Diagnostics.Stopwatch]::StartNew()
        $r = Invoke-Lazaro 'analisar', $env:SystemDrive, '--tudo', '--limite', '5'
        $resumo = ($r.Texto -split "`n" | Where-Object { $_ -match 'arquivos na lista' }) -join ''
        Write-Result ($r.Codigo -eq 0) ("unidade do Windows em {0:n0} s: {1}" -f $t.Elapsed.TotalSeconds, $resumo)
    }
}
finally { Remove-Item $pasta -Recurse -Force -ErrorAction SilentlyContinue }

if ($falhas) { throw "$falhas conferência(s) falharam" }
Write-Host "`nTudo certo."
