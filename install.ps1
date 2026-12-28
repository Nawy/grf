# Installs the latest grf for the current user, or updates it:
#   irm https://github.com/Nawy/grf/releases/latest/download/install.ps1 | iex
# To uninstall, delete %LOCALAPPDATA%\Programs\grf and take it off the user's Path.
& {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue' # it makes downloads very slow in Windows PowerShell

    $system = [Runtime.InteropServices.RuntimeInformation]::OSArchitecture
    $name = switch ("$system") {
        'X64' { 'grf-windows-x64.zip' }
        'Arm64' { 'grf-windows-arm64.zip' }
        default { throw "grf needs 64-bit Windows, this is $system" }
    }
    $source = 'https://github.com/Nawy/grf/releases/latest/download'
    $folder = Join-Path $env:LOCALAPPDATA 'Programs\grf'
    $temp = Join-Path ([IO.Path]::GetTempPath()) "grf-$([Guid]::NewGuid())"
    New-Item -ItemType Directory $temp | Out-Null
    try {
        Write-Host "Downloading $name"
        Invoke-WebRequest -UseBasicParsing "$source/$name" -OutFile "$temp\$name"
        Invoke-WebRequest -UseBasicParsing "$source/SHA256SUMS" -OutFile "$temp\SHA256SUMS"
        $hash = (Get-FileHash "$temp\$name" -Algorithm SHA256).Hash
        if ((Get-Content "$temp\SHA256SUMS") -notcontains "$($hash.ToLower())  $name") {
            throw "The checksum of $name is wrong. Nothing was installed."
        }
        New-Item -ItemType Directory $folder -Force | Out-Null
        Expand-Archive "$temp\$name" $folder -Force
    } finally {
        Remove-Item $temp -Recurse -Force
    }

    # Read and written as it is, so that parts like %USERPROFILE% stay in there.
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true)
    $path = [string]$key.GetValue('Path', '', 'DoNotExpandEnvironmentNames')
    if (($path -split ';') -notcontains $folder) {
        $new = (@($path.TrimEnd(';'), $folder) | Where-Object { $_ }) -join ';'
        $key.SetValue('Path', $new, 'ExpandString')
        # Setting any variable this way tells running programs about the change.
        [Environment]::SetEnvironmentVariable('grf-install', $null, 'User')
    }
    $key.Close()
    if (($env:Path -split ';') -notcontains $folder) { $env:Path += ";$folder" }

    Write-Host "Installed $(& "$folder\grf.exe" --version) in $folder"
    Write-Host 'Start it with: grf'
}
