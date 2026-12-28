# RayNu-V B11 guest agent for Windows. Inbox .NET SerialPort on COM2.
#Requires -Version 5.1

$ErrorActionPreference = "Stop"
$PortName = "COM2"
$PingSecs = 10
$Version = 1
$RxCap = 4096

function Get-SanitizedHost {
    $name = $env:COMPUTERNAME
    if (-not $name) { return "" }
    $clean = -join ($name.ToCharArray() | Where-Object { $_ -match '[A-Za-z0-9._-]' })
    if ($clean.Length -gt 63) { $clean = $clean.Substring(0, 63) }
    return $clean
}

function Test-GuestIPv4([string]$Ip) {
    $parts = $Ip.Split(".")
    if ($parts.Count -ne 4) { return $false }
    $octs = @()
    foreach ($p in $parts) {
        $n = 0
        if (-not [int]::TryParse($p, [ref]$n)) { return $false }
        if ($n -lt 0 -or $n -gt 255) { return $false }
        $octs += $n
    }
    if ($octs[0] -eq 0 -and $octs[1] -eq 0 -and $octs[2] -eq 0 -and $octs[3] -eq 0) { return $false }
    if ($octs[0] -eq 127) { return $false }
    if ($octs[0] -eq 255 -and $octs[1] -eq 255 -and $octs[2] -eq 255 -and $octs[3] -eq 255) { return $false }
    if ($octs[0] -eq 169 -and $octs[1] -eq 254) { return $false }
    return $true
}

function Get-GuestIPv4 {
    $found = New-Object System.Collections.Generic.List[string]
    try {
        $nics = [System.Net.NetworkInformation.NetworkInterface]::GetAllNetworkInterfaces() |
            Where-Object { $_.OperationalStatus -eq [System.Net.NetworkInformation.OperationalStatus]::Up }
        $addrs = $nics |
            ForEach-Object { $_.GetIPProperties().UnicastAddresses } |
            Where-Object { $_.Address.AddressFamily -eq [System.Net.Sockets.AddressFamily]::InterNetwork }
        foreach ($a in $addrs) {
            $ip = $a.Address.ToString()
            if ((Test-GuestIPv4 $ip) -and -not $found.Contains($ip)) {
                [void]$found.Add($ip)
            }
            if ($found.Count -ge 4) { break }
        }
    } catch {}
    return $found
}

function Write-GaLine($Port, [string]$Line) {
    try {
        $Port.Write($Line.TrimEnd("`r", "`n") + "`n")
    } catch {}
}

function Flush-GaPort($Port) {
    try { $Port.BaseStream.Flush() } catch {}
}

function Send-Ip($Port) {
    $ips = @(Get-GuestIPv4)
    $hostName = Get-SanitizedHost
    $body = if ($ips.Count -eq 0) { "none" } else { $ips -join "," }
    $extra = if ($hostName) { " host=$hostName" } else { "" }
    Write-GaLine $Port "GA1 IP $body$extra"
}

function Set-GuestTime([int64]$Unix) {
    try {
        $epoch = [DateTime]::new(1970, 1, 1, 0, 0, 0, [DateTimeKind]::Utc)
        $want = $epoch.AddSeconds($Unix)
        $now = [DateTime]::UtcNow
        if ([Math]::Abs(($now - $want).TotalSeconds) -le 1) { return "skip" }
        Set-Date -Date $want.ToLocalTime()
        return "ok"
    } catch {
        return "err"
    }
}

$port = New-Object System.IO.Ports.SerialPort $PortName, 115200, None, 8, One
$port.NewLine = "`n"
$port.ReadTimeout = 200
$port.WriteTimeout = 1000
$port.DtrEnable = $true
$port.RtsEnable = $true
$port.Open()

try {
    $hello = "GA1 HELLO windows $Version"
    $h = Get-SanitizedHost
    if ($h) { $hello += " host=$h" }
    Write-GaLine $port $hello
    Send-Ip $port
    $seq = 0
    $clock = [System.Diagnostics.Stopwatch]::StartNew()
    $buf = ""
    while ($true) {
        if ($clock.Elapsed.TotalSeconds -ge $PingSecs) {
            $seq++
            Write-GaLine $port "GA1 PING $seq"
            Send-Ip $port
            $clock.Restart()
        }
        try {
            $chunk = $port.ReadExisting()
        } catch {
            $chunk = ""
        }
        if ($chunk) {
            $buf += $chunk
            if ($buf.Length -gt $RxCap) { $buf = "" }
            while ($buf.Contains("`n")) {
                $idx = $buf.IndexOf("`n")
                $line = $buf.Substring(0, $idx).TrimEnd("`r")
                $buf = $buf.Substring($idx + 1)
                $parts = $line.Trim().Split(" ", [System.StringSplitOptions]::RemoveEmptyEntries)
                if ($parts.Count -lt 2 -or $parts[0] -ne "GA1") { continue }
                switch ($parts[1]) {
                    "TIME" {
                        if ($parts.Count -ge 3 -and $parts[2] -ne "unavailable") {
                            $unix = 0L
                            if ([int64]::TryParse($parts[2], [ref]$unix)) {
                                $status = Set-GuestTime $unix
                                Write-GaLine $port "GA1 ACK TIME $status"
                            } else {
                                Write-GaLine $port "GA1 ACK TIME bad"
                            }
                        }
                    }
                    "SHUTDOWN" {
                        Write-GaLine $port "GA1 ACK SHUTDOWN"
                        Flush-GaPort $port
                        Start-Process -FilePath "shutdown.exe" -ArgumentList "/s","/t","0","/f" -Wait
                    }
                    "REBOOT" {
                        Write-GaLine $port "GA1 ACK REBOOT"
                        Flush-GaPort $port
                        Start-Process -FilePath "shutdown.exe" -ArgumentList "/r","/t","0","/f" -Wait
                    }
                }
            }
        } else {
            Start-Sleep -Milliseconds 200
        }
    }
} finally {
    if ($port.IsOpen) { $port.Close() }
}
