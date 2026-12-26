param(
    [ValidateSet("x64", "arm64")]
    [string]$Arch = "x64",
    [string]$Version = "",
    [string]$PrebuiltDir = "",
    [string]$OutputDir = "Output",
    [switch]$SkipSetup,
    # Take Licenses\ThirdPartyNotices.txt from the prebuilt folder as it is instead of writing it: the release
    # workflow writes it where the Rust toolchain is and packages (and signs) in a job that has none.
    [switch]$UsePrebuiltNotices,
    # Sign the setup and the uninstaller it carries with the ShareX certificate, through sign-file.ps1 as Inno Setup's
    # sign tool. The release workflow's packaging job passes it once it has signed the executables.
    [switch]$Sign
)

$ErrorActionPreference = "Stop"

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
$cargoTomlPath = Join-Path $repoRoot "Cargo.toml"

if (-not $Version) {
    $inSection = $false
    foreach ($line in Get-Content -LiteralPath $cargoTomlPath -Encoding UTF8) {
        $trimmed = $line.Trim()
        if ($trimmed.StartsWith("[")) {
            $inSection = ($trimmed -eq "[workspace.package]")
            continue
        }
        if ($inSection -and $trimmed -match '^version\s*=\s*"([^"]+)"') {
            $Version = $matches[1]
            break
        }
    }
    if (-not $Version) {
        throw "Could not read [workspace.package] version from $cargoTomlPath"
    }
}

$targetTriple = if ($Arch -eq "arm64") { "aarch64-pc-windows-msvc" } else { "x86_64-pc-windows-msvc" }
if (-not $PrebuiltDir) {
    Write-Host "Building ShareX $Version for $targetTriple (profile=dist)..."
    & cargo build --manifest-path $cargoTomlPath --profile dist --target $targetTriple -p sharex -p sharex-trigger -p sharex-native-messaging-host --locked
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build failed with exit code $LASTEXITCODE"
    }
    $PrebuiltDir = Join-Path $repoRoot "target\$targetTriple\dist"
}

$resolvedPrebuilt = (Resolve-Path $PrebuiltDir).Path
foreach ($requiredExe in @("sharex.exe", "sharex-trigger.exe", "sharex-native-messaging-host.exe")) {
    $exePath = Join-Path $resolvedPrebuilt $requiredExe
    if (-not (Test-Path -LiteralPath $exePath -PathType Leaf)) {
        throw "Missing prebuilt Windows binary: $exePath"
    }
}
# FFmpeg's libraries for the Video editor (sharex-ffmpeg's build script) and
# ONNX Runtime for OCR and the Background remover, put next to the executables by sharex-onnx's build script and
# copied below with the other DLLs. Without it the release would start but OCR would report ONNX Runtime missing.
# Their licences and notices are in Licenses\.
foreach ($requiredFile in @("avcodec-63.dll", "avfilter-12.dll", "avformat-63.dll", "avutil-61.dll", "swresample-7.dll", "swscale-10.dll", "Licenses\FFmpeg_license.txt", "onnxruntime.dll", "onnxruntime_providers_shared.dll", "DirectML.dll", "Licenses\Microsoft.ML.OnnxRuntime.DirectML_license.txt", "Licenses\Microsoft.ML.OnnxRuntime.DirectML_ThirdPartyNotices.txt", "Licenses\Microsoft.AI.DirectML_license.txt", "Licenses\Microsoft.AI.DirectML_ThirdPartyNotices.txt")) {
    $filePath = Join-Path $resolvedPrebuilt $requiredFile
    if (-not (Test-Path -LiteralPath $filePath -PathType Leaf)) {
        throw "Missing $filePath (the build script of sharex-ffmpeg or sharex-onnx copies it there; see their build warnings)"
    }
}
# The Independent JPEG Group's acknowledgement for the JPEG writer, written by sharex-tools' build script.
$ijgNotice = Join-Path $resolvedPrebuilt "Licenses\libjpeg-turbo_license.txt"
if (-not (Test-Path -LiteralPath $ijgNotice -PathType Leaf)) {
    throw "Missing $ijgNotice (sharex-tools' build script writes it)"
}

# Every crate's and other third-party notice is written from Cargo.lock into the staged Licenses folder (#1354). Each
# candidate is tried, because `python` and `python3` can be the Microsoft Store's stub, which only opens the Store.
if ($UsePrebuiltNotices) {
    $prebuiltNotices = Join-Path $resolvedPrebuilt "Licenses\ThirdPartyNotices.txt"
    if (-not (Test-Path -LiteralPath $prebuiltNotices -PathType Leaf)) {
        throw "Missing $prebuiltNotices (-UsePrebuiltNotices takes the notices the build wrote)"
    }
} else {
    $python = @(@("py", "-3"), @("python3"), @("python")) | Where-Object {
        $exe = $_[0]
        $pyArgs = @($_ | Select-Object -Skip 1)
        (Get-Command $exe -ErrorAction SilentlyContinue) -and $(try { & $exe @pyArgs --version *> $null; $LASTEXITCODE -eq 0 } catch { $false })
    } | Select-Object -First 1
    if (-not $python) {
        throw "Python 3 is needed to write the third-party notices (scripts/third-party-notices.py)"
    }
    $noticesScript = Join-Path $repoRoot "scripts\third-party-notices.py"
}

New-Item -ItemType Directory -Path $OutputDir -Force | Out-Null
$resolvedOutput = (Resolve-Path $OutputDir).Path

$tempRoot = Join-Path ([System.IO.Path]::GetTempPath()) ("sharex-win-stage-" + [System.Guid]::NewGuid().ToString("N"))
$stageDir = Join-Path $tempRoot "stage"
New-Item -ItemType Directory -Path $stageDir -Force | Out-Null

try {
    Copy-Item -LiteralPath (Join-Path $resolvedPrebuilt "sharex.exe") -Destination (Join-Path $stageDir "sharex.exe") -Force
    Copy-Item -LiteralPath (Join-Path $resolvedPrebuilt "sharex-trigger.exe") -Destination (Join-Path $stageDir "sharex-trigger.exe") -Force
    Copy-Item -LiteralPath (Join-Path $resolvedPrebuilt "sharex-native-messaging-host.exe") -Destination (Join-Path $stageDir "sharex-native-messaging-host.exe") -Force
    # FFmpeg for recording and the video tools, put in the prebuilt folder by the release workflow (its licence comes
    # with the Licenses folder). A local package without it records with the FFmpeg the user sets up.
    $ffmpegPath = Join-Path $resolvedPrebuilt "ffmpeg.exe"
    if (Test-Path -LiteralPath $ffmpegPath -PathType Leaf) {
        Copy-Item -LiteralPath $ffmpegPath -Destination (Join-Path $stageDir "ffmpeg.exe") -Force
    } else {
        Write-Warning "No ffmpeg.exe in $resolvedPrebuilt; the package will not include FFmpeg."
    }

    Get-ChildItem -Path $resolvedPrebuilt -Filter "*.dll" -File | ForEach-Object {
        Copy-Item -LiteralPath $_.FullName -Destination (Join-Path $stageDir $_.Name) -Force
    }
    Copy-Item -LiteralPath (Join-Path $resolvedPrebuilt "Licenses") -Destination (Join-Path $stageDir "Licenses") -Recurse -Force
    # With -UsePrebuiltNotices the notices came with the Licenses folder copied above.
    if (-not $UsePrebuiltNotices) {
        $pythonArgs = @($python | Select-Object -Skip 1)
        & $python[0] @pythonArgs $noticesScript --output (Join-Path $stageDir "Licenses\ThirdPartyNotices.txt")
        if ($LASTEXITCODE -ne 0) {
            throw "scripts/third-party-notices.py failed"
        }
    }

    foreach ($manifest in @("host-manifest-chrome.json", "host-manifest-firefox.json")) {
        $fromPrebuilt = Join-Path $resolvedPrebuilt $manifest
        $fromRepo = Join-Path $repoRoot "crates\sharex-native-messaging-host\assets\$manifest"
        $src = if (Test-Path -LiteralPath $fromPrebuilt) { $fromPrebuilt } else { $fromRepo }
        Copy-Item -LiteralPath $src -Destination (Join-Path $stageDir $manifest) -Force
    }

    $iconFromPrebuilt = Join-Path $resolvedPrebuilt "ShareX_File_Icon.ico"
    $iconFromRepo = Join-Path $repoRoot "crates\sharex\assets\ShareX_File_Icon.ico"
    $iconSrc = if (Test-Path -LiteralPath $iconFromPrebuilt) { $iconFromPrebuilt } else { $iconFromRepo }
    Copy-Item -LiteralPath $iconSrc -Destination (Join-Path $stageDir "ShareX_File_Icon.ico") -Force

    $modelsDest = Join-Path $stageDir "Models"
    $modelsPrebuilt = Join-Path $resolvedPrebuilt "Models"
    if (Test-Path -LiteralPath $modelsPrebuilt -PathType Container) {
        Copy-Item -LiteralPath $modelsPrebuilt -Destination $modelsDest -Recurse -Force
    } else {
        New-Item -ItemType Directory -Path $modelsDest -Force | Out-Null
        foreach ($model in @("PP-OCRv6_small_det", "PP-OCRv6_small_rec", "cyrillic_PP-OCRv5_mobile_rec", "korean_PP-OCRv5_mobile_rec")) {
            $mDir = Join-Path $modelsDest $model
            New-Item -ItemType Directory -Path $mDir -Force | Out-Null
            foreach ($file in @("inference.onnx", "inference.yml")) {
                Copy-Item -LiteralPath (Join-Path $repoRoot "crates\sharex-ocr\models\$model\$file") -Destination (Join-Path $mDir $file) -Force
            }
        }
    }

    Copy-Item -LiteralPath (Join-Path $repoRoot "LICENSE.txt") -Destination (Join-Path $stageDir "LICENSE.txt") -Force

    # Portable archive (adds empty `Portable` marker file at the root)
    $portableStage = Join-Path $tempRoot "portable"
    Copy-Item -LiteralPath $stageDir -Destination $portableStage -Recurse -Force
    New-Item -ItemType File -Path (Join-Path $portableStage "Portable") -Force | Out-Null

    $portableZip = Join-Path $resolvedOutput "ShareX-$Version-portable-$Arch.zip"
    if (Test-Path -LiteralPath $portableZip) {
        Remove-Item -LiteralPath $portableZip -Force
    }
    Compress-Archive -Path (Join-Path $portableStage "*") -DestinationPath $portableZip -CompressionLevel Optimal
    Write-Host "Portable zip: $portableZip"

    if (-not $SkipSetup) {
        $iscc = Get-Command "ISCC.exe" -ErrorAction SilentlyContinue
        if (-not $iscc) {
            foreach ($candidate in @(
                "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
                "${env:ProgramFiles}\Inno Setup 6\ISCC.exe",
                "C:\ProgramData\chocolatey\bin\ISCC.exe"
            )) {
                if (Test-Path -LiteralPath $candidate) {
                    $iscc = Get-Command $candidate
                    break
                }
            }
        }
        if (-not $iscc) {
            throw "Inno Setup 6 compiler (ISCC.exe) not found."
        }

        $issPath = Join-Path $PSScriptRoot "ShareX-setup.iss"
        $isccArgs = @(
            "/DPlatform=$Arch",
            "/DMyAppVersion=$Version",
            "/DMyAppReleaseDirectory=$stageDir",
            "/DMyAppOutputDirectory=$resolvedOutput",
            "/DMyAppRootDirectory=$repoRoot"
        )
        if ($Sign) {
            # Inno Setup puts the quoted file name for $f and a quote for $q.
            $signScript = Join-Path $PSScriptRoot "sign-file.ps1"
            $isccArgs += '/Sartifact=pwsh -NoProfile -NonInteractive -ExecutionPolicy Bypass -File $q' + $signScript + '$q $f'
            $isccArgs += "/DSignSetup"
        }
        & $iscc.Source @isccArgs $issPath
        if ($LASTEXITCODE -ne 0) {
            throw "ISCC.exe failed with exit code $LASTEXITCODE"
        }
        Write-Host "Setup exe: $(Join-Path $resolvedOutput "ShareX-$Version-setup-$Arch.exe")"
    }
} finally {
    if (Test-Path -LiteralPath $tempRoot) {
        Remove-Item -LiteralPath $tempRoot -Recurse -Force -ErrorAction SilentlyContinue
    }
}
