<#
.SYNOPSIS
    Downloads Moonshine Voice v0.1.6 (Windows x86_64 DLLs + Streaming ORT models)
    and optional local GGUF LLMs + llama.cpp CPU runtime.
    Artifacts are gitignored and never committed.
#>
[CmdletBinding()]
param(
    [string]$MoonshineVersion = "0.1.6",
    [switch]$IncludeMedium,
    [switch]$IncludeLlmUltraLight
)

$ErrorActionPreference = "Stop"

$Root = Split-Path -Parent $PSScriptRoot
$ModelsDir = Join-Path $Root "models"
$MsTinyDir = Join-Path $ModelsDir "moonshine-tiny-streaming-en"
$MsSmallDir = Join-Path $ModelsDir "moonshine-small-streaming-en"
$MsMediumDir = Join-Path $ModelsDir "moonshine-medium-streaming-en"
$MsVendorDir = Join-Path $Root "vendor\moonshine\windows-x86_64"
$LlamaVendorDir = Join-Path $Root "vendor\llama\windows-x86_64"

New-Item -ItemType Directory -Force -Path $ModelsDir, $MsTinyDir, $MsSmallDir, $MsVendorDir | Out-Null

function Get-FileChecked {
    param(
        [string]$Url,
        [string]$Dest,
        [string]$ExpectedSha256 = ""
    )

    if (Test-Path $Dest) {
        if (-not $ExpectedSha256) {
            Write-Host "[OK] Already present: $Dest"
            return
        }
        $actual = (Get-FileHash -Path $Dest -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($actual -eq $ExpectedSha256.ToLowerInvariant()) {
            Write-Host "[OK] Already present & verified: $Dest"
            return
        }
    }

    Write-Host "[DL] $Url -> $Dest"
    & curl.exe -fL --retry 3 --retry-delay 2 -o $Dest $Url
    if ($LASTEXITCODE -ne 0) {
        throw "Failed to download $Url (exit code $LASTEXITCODE)"
    }

    if ($ExpectedSha256) {
        $actual = (Get-FileHash -Path $Dest -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($actual -ne $ExpectedSha256.ToLowerInvariant()) {
            Remove-Item -Force $Dest -ErrorAction SilentlyContinue
            throw "SHA256 mismatch for $Dest. Expected $ExpectedSha256, got $actual"
        }
        Write-Host "[OK] Verified SHA256: $Dest"
    }
}

# 1. Extract Moonshine v0.1.6 Windows x86_64 DLLs (moonshine.dll + onnxruntime.dll)
$MsWheel = Join-Path $env:TEMP "moonshine_voice-$MoonshineVersion-py3-none-win_amd64.whl"
$MsDll = Join-Path $MsVendorDir "moonshine.dll"
$OrtDll = Join-Path $MsVendorDir "onnxruntime.dll"
if (-not (Test-Path $MsDll) -or -not (Test-Path $OrtDll)) {
    $pypiMeta = Invoke-RestMethod "https://pypi.org/pypi/moonshine-voice/$MoonshineVersion/json"
    $winWheel = $pypiMeta.urls | Where-Object { $_.filename -like "*win_amd64.whl" } | Select-Object -First 1
    if (-not $winWheel) { throw "Could not find win_amd64 wheel for moonshine-voice $MoonshineVersion" }
    Get-FileChecked -Url $winWheel.url -Dest $MsWheel -ExpectedSha256 $winWheel.digests.sha256

    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = [System.IO.Compression.ZipFile]::OpenRead($MsWheel)
    try {
        foreach ($entryName in @("moonshine_voice/moonshine.dll", "moonshine_voice/onnxruntime.dll")) {
            $entry = $zip.GetEntry($entryName)
            if (-not $entry) { throw "$entryName not found in wheel" }
            $outPath = Join-Path $MsVendorDir (Split-Path -Leaf $entryName)
            [System.IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $outPath, $true)
            Write-Host "[OK] Extracted: $outPath"
        }
    } finally {
        $zip.Dispose()
        Remove-Item -Force $MsWheel -ErrorAction SilentlyContinue
    }
} else {
    Write-Host "[OK] Moonshine DLLs already present in $MsVendorDir"
}

# 2. Download Moonshine Streaming v2 ORT models
$MsStreamingFiles = @(
    "adapter.ort",
    "cross_kv.ort",
    "decoder_kv.ort",
    "encoder.ort",
    "frontend.model.ort",
    "frontend.weights.ort",
    "streaming_config.json",
    "tokenizer.bin"
)

foreach ($f in $MsStreamingFiles) {
    Get-FileChecked -Url "https://download.moonshine.ai/model/tiny-streaming-en/quantized_26_11_02/$f" -Dest (Join-Path $MsTinyDir $f)
    Get-FileChecked -Url "https://download.moonshine.ai/model/small-streaming-en/quantized_26_11_02/$f" -Dest (Join-Path $MsSmallDir $f)
    if ($IncludeMedium) {
        New-Item -ItemType Directory -Force -Path $MsMediumDir | Out-Null
        Get-FileChecked -Url "https://download.moonshine.ai/model/medium-streaming-en/quantized_26_11_02/$f" -Dest (Join-Path $MsMediumDir $f)
    }
}

# 3. Optional local LLM model + llama.cpp Windows x64 CPU runtime
if ($IncludeLlmUltraLight) {
    New-Item -ItemType Directory -Force -Path $LlamaVendorDir | Out-Null
    $LlamaServer = Join-Path $LlamaVendorDir "llama-server.exe"
    if (-not (Test-Path $LlamaServer)) {
        $LlamaZip = Join-Path $env:TEMP "llama-b12855-bin-win-cpu-x64.zip"
        Get-FileChecked `
            -Url "https://github.com/ggml-org/llama.cpp/releases/download/b12855/llama-b12855-bin-win-cpu-x64.zip" `
            -Dest $LlamaZip `
            -ExpectedSha256 "1779f4a2536035a2e0e83d8c405705dc335e656962da28ad0e2696563c4d9959"
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        $zip = [System.IO.Compression.ZipFile]::OpenRead($LlamaZip)
        try {
            foreach ($entry in $zip.Entries) {
                $leaf = Split-Path -Leaf $entry.FullName
                if ($leaf -eq "llama-server.exe" -or $leaf -like "*.dll") {
                    $outPath = Join-Path $LlamaVendorDir $leaf
                    [System.IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $outPath, $true)
                    Write-Host "[OK] Extracted: $outPath"
                }
            }
        } finally {
            $zip.Dispose()
            Remove-Item -Force $LlamaZip -ErrorAction SilentlyContinue
        }
    } else {
        Write-Host "[OK] llama.cpp runtime already present in $LlamaVendorDir"
    }

    $Dir = Join-Path $ModelsDir "lfm2.5-350m-qad-q4_0"
    New-Item -ItemType Directory -Force -Path $Dir | Out-Null
    Get-FileChecked `
        -Url "https://huggingface.co/LiquidAI/LFM2.5-350M-GGUF/resolve/main/LFM2.5-350M-QAD-Q4_0.gguf" `
        -Dest (Join-Path $Dir "LFM2.5-350M-QAD-Q4_0.gguf") `
        -ExpectedSha256 "3d10b6ab8fc91a919534b9558e266255aca0bbc7f6d015963599aa9e74e05b1d"
}

Write-Host ""
Write-Host "Models & runtimes ready in models/ and vendor/."
