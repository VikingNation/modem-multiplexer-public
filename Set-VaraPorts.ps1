param([switch]$Restore)
# Moves each VARA instance's TCP/KISS ports behind the mux (or back with -Restore).
$Enc = [System.Text.Encoding]::GetEncoding(28591)
$map = @(
    @{ Dir = 'C:\VARA';           Cmd = 8300; Kiss = 8100; MCmd = 18300; MKiss = 18100 },
    @{ Dir = 'C:\VARA-Instance2'; Cmd = 8400; Kiss = 8101; MCmd = 18400; MKiss = 18101 }
)
$stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
foreach ($m in $map) {
    $ini = Join-Path $m.Dir 'VARA.ini'
    $cmd  = if ($Restore) { $m.Cmd }  else { $m.MCmd }
    $kiss = if ($Restore) { $m.Kiss } else { $m.MKiss }
    Copy-Item -LiteralPath $ini -Destination "$ini.$stamp.bak"
    $t = [IO.File]::ReadAllText($ini, $Enc)
    $t = $t -replace '(?m)^TCP Command Port=\d+', "TCP Command Port=$cmd"
    $t = $t -replace '(?m)^KISS Port=\d+', "KISS Port=$kiss"
    [IO.File]::WriteAllText($ini, $t, $Enc)
    Write-Host "$ini -> TCP Command Port=$cmd, KISS Port=$kiss (backup $ini.$stamp.bak)"
}
