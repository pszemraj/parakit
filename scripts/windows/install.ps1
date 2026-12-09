# Install a built Parakit Windows app directory into a per-user app directory.

param(
    [Parameter(Mandatory = $true)]
    [string]$BundleDir,

    [Parameter(Mandatory = $true)]
    [string]$InstallDir,

    [switch]$NoUserPath,

    [switch]$QuantizerOnly
)

$ErrorActionPreference = "Stop"

$scriptDir = Split-Path -Parent $PSCommandPath
. (Join-Path $scriptDir "common.ps1")

function Assert-Bundle {
    param(
        [Parameter(Mandatory = $true)]
        [string]$Path
    )

    if (-not (Test-Path -LiteralPath $Path -PathType Container)) {
        throw "Bundle directory does not exist: $Path"
    }

    $manifestPath = Join-Path $Path "parakit-runtime-manifest.json"
    if (-not (Test-Path -LiteralPath $manifestPath -PathType Leaf)) {
        throw "Bundle is missing required runtime manifest: parakit-runtime-manifest.json"
    }

    try {
        $manifest = Get-Content -LiteralPath $manifestPath -Raw | ConvertFrom-Json
    } catch {
        throw "Bundle runtime manifest is not valid JSON: $manifestPath"
    }

    if ($null -eq $manifest.required_files) {
        throw "Bundle runtime manifest is missing required_files"
    }

    $requiredFiles = @($manifest.required_files)
    if ($requiredFiles.Count -eq 0) {
        throw "Bundle runtime manifest required_files is empty"
    }

    if (-not ($requiredFiles -contains "parakit.exe")) {
        throw "Bundle runtime manifest required_files must include parakit.exe"
    }

    foreach ($required in $requiredFiles) {
        Assert-FlatBundleFileName -Name $required
        $candidate = Join-Path $Path $required
        if (-not (Test-Path -LiteralPath $candidate -PathType Leaf)) {
            throw "Bundle is missing required runtime file: $required"
        }
    }
    if (Test-Path -LiteralPath (Join-Path $Path "crispasr-quantize.exe") -PathType Container) {
        throw "Bundle quantizer must be a file: crispasr-quantize.exe"
    }

    return $manifest
}

function Assert-InstallDir {
    param(
        [Parameter(Mandatory = $true)]
        [string]$Path
    )

    $full = Get-FullPath $Path
    $trimmed = $full.TrimEnd([System.IO.Path]::DirectorySeparatorChar)
    $root = [System.IO.Path]::GetPathRoot($full).TrimEnd([System.IO.Path]::DirectorySeparatorChar)

    if ([string]::IsNullOrWhiteSpace($trimmed) -or $trimmed -eq $root) {
        throw "Refusing to install into an unsafe directory: $full"
    }

    $forbiddenTrees = @(
        $env:SystemRoot,
        $env:ProgramFiles,
        ${env:ProgramFiles(x86)}
    ) | Where-Object { -not [string]::IsNullOrWhiteSpace($_) }

    foreach ($entry in $forbiddenTrees) {
        $entryFull = (Get-FullPath $entry).TrimEnd([System.IO.Path]::DirectorySeparatorChar)
        $prefix = $entryFull + [System.IO.Path]::DirectorySeparatorChar
        if (
            $trimmed.Equals($entryFull, [System.StringComparison]::OrdinalIgnoreCase) -or
            $trimmed.StartsWith($prefix, [System.StringComparison]::OrdinalIgnoreCase)
        ) {
            throw "Refusing to install into an admin/system directory: $full"
        }
    }

    $forbiddenExact = @(
        $env:USERPROFILE,
        $env:LOCALAPPDATA
    ) | Where-Object { -not [string]::IsNullOrWhiteSpace($_) }

    foreach ($entry in $forbiddenExact) {
        $entryFull = (Get-FullPath $entry).TrimEnd([System.IO.Path]::DirectorySeparatorChar)
        if ($trimmed.Equals($entryFull, [System.StringComparison]::OrdinalIgnoreCase)) {
            throw "Refusing to install into an unsafe directory: $full"
        }
    }
}

function Normalize-PathEntry {
    param(
        [Parameter(Mandatory = $true)]
        [string]$Entry
    )

    $expanded = [System.Environment]::ExpandEnvironmentVariables($Entry.Trim())
    if ([string]::IsNullOrWhiteSpace($expanded)) {
        return ""
    }

    try {
        return (Get-FullPath $expanded).TrimEnd([System.IO.Path]::DirectorySeparatorChar)
    } catch {
        return $expanded.TrimEnd([System.IO.Path]::DirectorySeparatorChar)
    }
}

function Add-UserPathEntry {
    param(
        [Parameter(Mandatory = $true)]
        [string]$Path
    )

    $target = (Get-FullPath $Path).TrimEnd([System.IO.Path]::DirectorySeparatorChar)
    $current = [System.Environment]::GetEnvironmentVariable("Path", "User")
    $entries = @()
    if (-not [string]::IsNullOrWhiteSpace($current)) {
        $entries = $current -split ";" | Where-Object { -not [string]::IsNullOrWhiteSpace($_) }
    }

    foreach ($entry in $entries) {
        $normalized = Normalize-PathEntry $entry
        if ($normalized.Equals($target, [System.StringComparison]::OrdinalIgnoreCase)) {
            return $false
        }
    }

    $newValue = if ([string]::IsNullOrWhiteSpace($current)) {
        $target
    } else {
        "$target;$current"
    }

    [System.Environment]::SetEnvironmentVariable("Path", $newValue, "User")
    return $true
}

function Test-DllResolvable {
    param(
        [Parameter(Mandatory = $true)]
        [string]$Name,

        [string[]]$ExtraDirs = @()
    )

    $searchDirs = @($ExtraDirs) + @($env:Path -split ";")
    foreach ($dir in $searchDirs) {
        if ([string]::IsNullOrWhiteSpace($dir)) {
            continue
        }
        $expanded = [System.Environment]::ExpandEnvironmentVariables($dir)
        if ([string]::IsNullOrWhiteSpace($expanded)) {
            continue
        }
        $candidate = Join-Path $expanded $Name
        if (Test-Path -LiteralPath $candidate -PathType Leaf) {
            return $true
        }
    }

    return $false
}

function Get-MissingExternalDlls {
    param(
        [string[]]$Dlls,

        [Parameter(Mandatory = $true)]
        [string]$BundleDir,

        [Parameter(Mandatory = $true)]
        [string]$Context,

        [string[]]$ExtraDirs = @()
    )

    $missing = @()
    foreach ($dll in @($Dlls) | Where-Object { -not [string]::IsNullOrWhiteSpace($_) }) {
        Assert-FlatBundleFileName -Name $dll -Context $Context
        if (-not (Test-DllResolvable -Name $dll -ExtraDirs (@($BundleDir) + $ExtraDirs))) {
            $missing += $dll
        }
    }
    return $missing
}

function Assert-ExternalRuntimeDependencies {
    param(
        [Parameter(Mandatory = $true)]
        $Manifest,

        [Parameter(Mandatory = $true)]
        [string]$BundleDir
    )

    if ($null -ne $Manifest.cuda) {
        Assert-CudaExternalDlls -Cuda $Manifest.cuda -BundleDir $BundleDir
    }
    if ($null -ne $Manifest.vulkan) {
        Assert-VulkanExternalDlls -Vulkan $Manifest.vulkan -BundleDir $BundleDir
    }
}

function Assert-CudaExternalDlls {
    param(
        [Parameter(Mandatory = $true)]
        $Cuda,

        [Parameter(Mandatory = $true)]
        [string]$BundleDir
    )

    if ($null -ne $Cuda.external_dlls_bundled -and [bool]$Cuda.external_dlls_bundled) {
        return
    }

    $missing = @(Get-MissingExternalDlls `
        -Dlls @($Cuda.external_dlls) `
        -BundleDir $BundleDir `
        -Context "CUDA external DLL")

    if ($missing.Count -gt 0) {
        $version = if ([string]::IsNullOrWhiteSpace($Cuda.toolkit_version)) { "the build" } else { $Cuda.toolkit_version }
        throw "CUDA bundle expects external runtime DLLs that are not loadable from the installed app directory or PATH: $($missing -join ', '). Install the CUDA Toolkit matching $version and add its bin directory to PATH, copy the DLLs into the bundle directory, or rebuild with --bundle-cuda-dlls. CUDA_PATH alone is not a Windows loader search path."
    }
}

function Assert-VulkanExternalDlls {
    param(
        [Parameter(Mandatory = $true)]
        $Vulkan,

        [Parameter(Mandatory = $true)]
        [string]$BundleDir
    )

    $systemDir = [System.Environment]::SystemDirectory
    $missing = @(Get-MissingExternalDlls `
        -Dlls @($Vulkan.external_dlls) `
        -BundleDir $BundleDir `
        -Context "Vulkan external DLL" `
        -ExtraDirs @($systemDir))

    if ($missing.Count -gt 0) {
        throw "Vulkan bundle expects the driver-provided loader DLLs that were not found: $($missing -join ', '). Install or update the NVIDIA, AMD, or Intel GPU driver, or install the CPU bundle on machines without a Vulkan-capable driver."
    }
}

function Invoke-InstallSmoke {
    param(
        [Parameter(Mandatory = $true)]
        [string]$Path,

        [switch]$SilentSuccess
    )

    $exe = Join-Path $Path "parakit.exe"
    try {
        & $exe --version > $null
        $code = $LASTEXITCODE
    } catch {
        throw "Installed parakit.exe failed to start. This usually means a runtime DLL is missing. $($_.Exception.Message)"
    }

    if ($code -eq -1073741515 -or $code -eq 3221225781) {
        throw "Installed parakit.exe failed to start with 0xC0000135 (STATUS_DLL_NOT_FOUND). A required runtime DLL is missing; check the bundle manifest external_dlls entries."
    }
    if ($code -ne 0) {
        throw "Installed parakit loader smoke test failed with exit code $code"
    }

    if (-not $SilentSuccess) {
        Write-Host "Smoke: parakit --version OK"
    }
}

function Install-Bundle {
    param(
        [Parameter(Mandatory = $true)]
        [string]$Source,

        [Parameter(Mandatory = $true)]
        [string]$Destination
    )

    $marker = Join-Path $Destination ".parakit-install"
    $defaultInstall = Get-FullPath (Get-DefaultInstallDir)
    $isDefaultInstall = $Destination.Equals(
        $defaultInstall,
        [System.StringComparison]::OrdinalIgnoreCase
    )

    $destinationExists = Test-Path -LiteralPath $Destination
    if ($destinationExists -and -not (Test-Path -LiteralPath $Destination -PathType Container)) {
        throw "Refusing to replace a non-directory install path: $Destination"
    }

    if ($destinationExists) {
        if ($isDefaultInstall -or (Test-Path -LiteralPath $marker -PathType Leaf)) {
            Write-Host "Replacing existing install directory: $Destination"
        } else {
            $existingEntry = Get-ChildItem -LiteralPath $Destination -Force | Select-Object -First 1
            if ($null -ne $existingEntry) {
                throw "Refusing to install into existing non-empty custom directory without .parakit-install marker: $Destination. Choose an empty install directory or move the existing directory aside."
            }
        }
    }

    $parent = Split-Path -Parent $Destination
    New-Item -ItemType Directory -Path $parent -Force | Out-Null
    $leaf = Split-Path -Leaf $Destination
    $nonce = [System.Guid]::NewGuid().ToString("N")
    $staging = Join-Path $parent ".$leaf.installing-$nonce"
    $backup = Join-Path $parent ".$leaf.backup-$nonce"
    $backupCreated = $false
    $newInstallPlaced = $false

    try {
        New-Item -ItemType Directory -Path $staging | Out-Null

        Get-ChildItem -LiteralPath $Source -Force |
            ForEach-Object {
                Copy-Item -LiteralPath $_.FullName -Destination $staging -Recurse -Force
            }

        $installedQuantizer = Join-Path $Destination "crispasr-quantize.exe"
        if ((Test-Path -LiteralPath $installedQuantizer -PathType Leaf) -and
            -not (Test-Path -LiteralPath (Join-Path $staging "crispasr-quantize.exe"))) {
            Copy-Item -LiteralPath $installedQuantizer -Destination $staging
        }

        Set-Content -LiteralPath (Join-Path $staging ".parakit-install") -Value "parakit windows install" -Encoding ascii
        Invoke-InstallSmoke -Path $staging -SilentSuccess

        if ($destinationExists) {
            # A provider move can transfer individual files after a directory
            # rename fails on a locked file.
            [System.IO.Directory]::Move($Destination, $backup)
            $backupCreated = $true
        }

        [System.IO.Directory]::Move($staging, $Destination)
        $newInstallPlaced = $true
        Invoke-InstallSmoke -Path $Destination
    } catch {
        $installError = $_
        try {
            if ($newInstallPlaced -and (Test-Path -LiteralPath $Destination)) {
                Remove-Item -LiteralPath $Destination -Recurse -Force
            }
            if ($backupCreated -and (Test-Path -LiteralPath $backup -PathType Container)) {
                [System.IO.Directory]::Move($backup, $Destination)
            }
        } catch {
            throw "Install failed and the previous installation could not be restored automatically. It remains at ${backup}. Original error: $($installError.Exception.Message). Rollback error: $($_.Exception.Message)"
        }
        throw $installError
    } finally {
        if (Test-Path -LiteralPath $staging) {
            Remove-Item -LiteralPath $staging -Recurse -Force
        }
    }

    # The replacement has passed its smoke test. Backup cleanup may remove
    # some files before failing, so the backup is no longer a rollback target.
    if ($backupCreated) {
        try {
            Remove-Item -LiteralPath $backup -Recurse -Force
        } catch {
            Write-Warning "Parakit was installed, but the obsolete backup could not be fully removed: $backup. $($_.Exception.Message)"
        }
    }
}

Assert-NativeWindows "This installer"

$bundleFull = (Resolve-Path -LiteralPath $BundleDir).Path
$installFull = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($InstallDir)
Assert-InstallDir $installFull

if ($QuantizerOnly) {
    Assert-ExistingParakitInstall $installFull
    $source = Join-Path $bundleFull "crispasr-quantize.exe"
    if (-not (Test-Path -LiteralPath $source -PathType Leaf)) {
        throw "Bundle is missing the quantizer file: $source"
    }
    $destination = Join-Path $installFull "crispasr-quantize.exe"
    $nonce = [System.Guid]::NewGuid().ToString("N")
    $staging = Join-Path $installFull ".crispasr-quantize.installing-$nonce"
    try {
        # Finish the copy before replacing a working helper.
        [System.IO.File]::Copy($source, $staging)
        (Get-Item -LiteralPath $staging -Force).IsReadOnly = $false
        if (Test-Path -LiteralPath $destination -PathType Leaf) {
            $installed = Get-Item -LiteralPath $destination -Force
            $wasReadOnly = $installed.IsReadOnly
            if ($wasReadOnly) {
                $installed.IsReadOnly = $false
            }
            try {
                [System.IO.File]::Replace($staging, $destination, [NullString]::Value)
            } catch {
                if ($wasReadOnly) {
                    try {
                        $installed.IsReadOnly = $true
                    } catch {
                        Write-Warning "Could not restore the quantizer's read-only attribute: $destination. $($_.Exception.Message)"
                    }
                }
                throw
            }
        } else {
            [System.IO.File]::Move($staging, $destination)
        }
    } finally {
        if (Test-Path -LiteralPath $staging) {
            try {
                Remove-Item -LiteralPath $staging -Force
            } catch {
                Write-Warning "Could not remove the staged quantizer: $staging. $($_.Exception.Message)"
            }
        }
    }
    Write-Host "Installed: $destination"
    return
}

$manifest = Assert-Bundle $bundleFull
Assert-ExternalRuntimeDependencies -Manifest $manifest -BundleDir $bundleFull

Install-Bundle -Source $bundleFull -Destination $installFull
Write-Host "Installed: $installFull"

if ($NoUserPath) {
    Write-Host "User PATH: skipped"
} else {
    try {
        $added = Add-UserPathEntry $installFull
        if ($added) {
            Write-Host "User PATH: added $installFull"
        } else {
            Write-Host "User PATH: already contains $installFull"
        }
    } catch {
        Write-Warning "User PATH update failed: $($_.Exception.Message)"
        Write-Host "User PATH: not changed"
        Write-Host "Run directly: $(Join-Path $installFull 'parakit.exe')"
    }
}
