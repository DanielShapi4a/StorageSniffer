# Runs on a disposable Windows machine with administrator rights. Makes a small NTFS drive in a
# file, fills it with known contents, and checks both scans against what Windows reports.
$ErrorActionPreference = 'Stop'
$cli = "$PSScriptRoot\..\target\release\sniffer-cli.exe"
$vhd = Join-Path $env:RUNNER_TEMP 'sniffer.vhdx'
$letter = 'S'
function Diskpart($lines) {
    $f = New-TemporaryFile
    $lines | Set-Content $f -Encoding ascii
    $out = diskpart.exe /s $f
    if ($LASTEXITCODE) { throw ($out -join "`n") }
}
Diskpart "create vdisk file=`"$vhd`" maximum=2048 type=expandable", "select vdisk file=`"$vhd`"",
    'attach vdisk', 'create partition primary', 'format fs=ntfs quick label=SNIFFER', "assign letter=$letter"
$bad = 0
function Check($what, $want, $got) {
    if ($want -eq $got) { "ok    $what = $got" } else { "WRONG $what : wanted $want, got $got"; $script:bad++ }
}
try {
    $r = "${letter}:"
    $rnd = [Random]::new(1)
    New-Item -ItemType Directory "$r\many", "$r\links", "$r\packed", "$r\deep" | Out-Null
    foreach ($i in 1..5000) {
        $len = @(0, 10, 700, 5000, 20000)[$rnd.Next(5)]
        [IO.File]::WriteAllBytes("$r\many\file number $i.dat", [byte[]]::new($len))
    }
    foreach ($i in 1..2500) { [IO.File]::Delete("$r\many\file number $($i * 2).dat") }
    $noise = [byte[]]::new(3000000); $rnd.NextBytes($noise)
    [IO.File]::WriteAllBytes("$r\noise.bin", $noise)
    # NTFS compression, a sparse file and a hidden stream.
    compact /c "$r\packed" | Out-Null
    [IO.File]::WriteAllBytes("$r\packed\zeros.bin", [byte[]]::new(5000000))
    fsutil file createnew "$r\sparse.bin" 100000000 | Out-Null
    fsutil sparse setflag "$r\sparse.bin"; fsutil sparse setrange "$r\sparse.bin" 0 99999744 | Out-Null
    [IO.File]::WriteAllBytes("$r\stream.txt", [byte[]]::new(100))
    Set-Content "$r\stream.txt:hidden" -Value $noise -AsByteStream
    # One file under 21 names, a loop back to the drive, a path longer than 260, other scripts.
    [IO.File]::WriteAllBytes("$r\linked.bin", $noise)
    foreach ($i in 1..20) { New-Item -ItemType HardLink "$r\links\name $i" -Target "$r\linked.bin" | Out-Null }
    New-Item -ItemType Junction "$r\deep\loop" -Target "$r\" | Out-Null
    $p = "\\?\$r\deep"
    foreach ($i in 1..30) { $p += "\level number $i"; [IO.Directory]::CreateDirectory($p) | Out-Null }
    [IO.File]::WriteAllBytes("$p\bottom.bin", [byte[]]::new(12345))
    [IO.File]::WriteAllBytes("$r\deep\$([char]0x5E9)$([char]0x5DC)$([char]0x5D5)$([char]0x5DD).txt", [byte[]]::new(50000))
    Write-VolumeCache $letter

    $volume = Get-Volume $letter
    # Windows also counts space that NTFS only keeps in reserve. No file has it, so no scan finds it.
    $info = fsutil fsinfo ntfsinfo $r
    $reserved = ($info | Select-String 'Total Reserved Clusters\s*:\s*([\d,]+)').Matches[0].Groups[1].Value -replace ','
    $usedNow = $volume.Size - $volume.SizeRemaining - [long]$reserved * 4096
    "used without the reserve: $usedNow"
    foreach ($method in 'index', 'walk') {
        "--- $method"
        & $cli $r "--$method"
        if ($LASTEXITCODE) { throw "the $method scan failed" }
        $got = @{}
        & $cli $r "--$method" --list | ForEach-Object { $a = $_ -split "`t"; $got[$a[0]] = @([long]$a[1], [long]$a[2]) }
        $want = 0; $sum = 0
        Get-ChildItem "$r\many" -File | ForEach-Object { $want += $_.Length; $sum += $got["many/$($_.Name)"][0] }
        Check "$method many, total length" $want $sum
        Check "$method many, deleted files" 0 ($got.Keys.Where({ $_ -like 'many/*' }).Count - 2500)
        Check "$method packed length" 5000000 $got['packed/zeros.bin'][0]
        Check "$method packed takes almost nothing" $true ($got['packed/zeros.bin'][1] -lt 100000)
        Check "$method sparse length" 100000000 $got['sparse.bin'][0]
        Check "$method sparse takes almost nothing" $true ($got['sparse.bin'][1] -lt 1000000)
        Check "$method linked file counted once" 3000000 (($got.Keys.Where({ $_ -eq 'linked.bin' -or $_ -like 'links/*' }) | ForEach-Object { $got[$_][0] } | Measure-Object -Sum).Sum)
        Check "$method loop not followed" 0 $got.Keys.Where({ $_ -like 'deep/loop/*' }).Count
        Check "$method long path found" 1 $got.Keys.Where({ $_ -like 'deep/*/bottom.bin' }).Count
        Check "$method Hebrew name found" 1 $got.Keys.Where({ $_ -eq "deep/$([char]0x5E9)$([char]0x5DC)$([char]0x5D5)$([char]0x5DD).txt" }).Count
        if ($method -eq 'index') {
            Check 'index hidden stream counted' $true ($got['stream.txt'][1] -ge 3000000)
            $total = [long]((& $cli $r --index | Select-String '^on disk\s+(\d+)').Matches[0].Groups[1].Value)
            Check 'index total equals used space, within 1 MB' $true ([Math]::Abs($total - $usedNow) -lt 1MB)
        }
    }
    '--- a file packed with compact /exe, which only works on C: here'
    $pack = 'C:\sniffer-packed'
    New-Item -ItemType Directory $pack | Out-Null
    Copy-Item "$env:WINDIR\System32\shell32.dll" $pack
    $said = compact /c /exe:lzx "$pack\shell32.dll"
    if (-not ($said -match '1 files within')) { throw ($said -join "`n") }
    Write-VolumeCache C
    $length = (Get-Item "$pack\shell32.dll").Length
    foreach ($line in (cmd /c "$cli C: --index --list | findstr /b sniffer-packed/"), (& $cli $pack --walk --list | Select-String 'shell32')) {
        "$line"
        $a = "$line" -split "`t"
        Check 'packed file, length' $length ([long]$a[1])
        Check 'packed file takes less than its length' $true ([long]$a[2] -gt 100000 -and [long]$a[2] -lt $length * 0.8)
    }
    '--- the whole C: drive, for speed'
    & $cli C: --index
    & $cli C: --walk
}
finally {
    Diskpart "select vdisk file=`"$vhd`"", 'detach vdisk'
    Remove-Item $vhd
}
if ($bad) { throw "$bad checks failed" }
