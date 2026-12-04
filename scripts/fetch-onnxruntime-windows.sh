#!/usr/bin/env bash
#
# Download the pinned ONNX Runtime DirectML build and the DirectML
# redistributable from NuGet, verify their SHA-256, and extract the two x64
# DLLs and their licences into dist/onnxruntime/.
#
# The package script stages that folder into the installer's bin, and a
# development build of the editor loads it from there. Bumping a version means
# changing both the version and its checksum below, and checking that a GPU
# scan still works.

set -euo pipefail

repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)

ort_version=1.24.4
ort_sha256=57e9f11b73437bef7a309496135d4c1f96b1a8e9ddba60013fa27bfc1d788681
dml_version=1.15.4
dml_sha256=4e7cb7ddce8cf837a7a75dc029209b520ca0101470fcdf275c1f49736a3615b9

out=$repo_root/dist/onnxruntime
stamp=$out/versions.txt
stamp_text="onnxruntime $ort_version directml $dml_version"

die() {
    printf 'error: %s\n' "$*" >&2
    exit 1
}

if [[ -f $out/onnxruntime.dll && -f $out/DirectML.dll && -f $stamp ]] &&
    [[ "$(cat "$stamp")" == "$stamp_text" ]]; then
    echo "ONNX Runtime $ort_version is already in $out"
    exit 0
fi

for tool in curl unzip sha256sum; do
    command -v "$tool" >/dev/null 2>&1 || die "$tool is not on PATH"
done

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

verify() {
    local actual
    actual=$(sha256sum "$1" | cut -d' ' -f1)
    [[ $actual == "$2" ]] ||
        die "checksum mismatch for $(basename "$1"): expected $2, got $actual"
}

curl -fsSL -o "$tmp/ort.nupkg" \
    "https://api.nuget.org/v3-flatcontainer/microsoft.ml.onnxruntime.directml/$ort_version/microsoft.ml.onnxruntime.directml.$ort_version.nupkg" ||
    die "could not download the ONNX Runtime package"
curl -fsSL -o "$tmp/dml.nupkg" \
    "https://api.nuget.org/v3-flatcontainer/microsoft.ai.directml/$dml_version/microsoft.ai.directml.$dml_version.nupkg" ||
    die "could not download the DirectML package"

verify "$tmp/ort.nupkg" "$ort_sha256"
verify "$tmp/dml.nupkg" "$dml_sha256"

rm -rf "$out"
mkdir -p "$out"

unzip -q -o -j "$tmp/ort.nupkg" runtimes/win-x64/native/onnxruntime.dll LICENSE ThirdPartyNotices.txt -d "$out" ||
    die "could not extract the ONNX Runtime files"
# The DirectML package carries a ThirdPartyNotices.txt of its own, so the
# ONNX Runtime copies are renamed before that one is unpacked.
mv "$out/LICENSE" "$out/onnxruntime-LICENSE.txt"
mv "$out/ThirdPartyNotices.txt" "$out/onnxruntime-ThirdPartyNotices.txt"

unzip -q -o -j "$tmp/dml.nupkg" bin/x64-win/DirectML.dll LICENSE.txt ThirdPartyNotices.txt -d "$out" ||
    die "could not extract the DirectML files"
mv "$out/LICENSE.txt" "$out/DirectML-LICENSE.txt"
mv "$out/ThirdPartyNotices.txt" "$out/DirectML-ThirdPartyNotices.txt"

[[ -f $out/onnxruntime.dll ]] || die "no onnxruntime.dll in the ONNX Runtime package"
[[ -f $out/DirectML.dll ]] || die "no DirectML.dll in the DirectML package"

printf '%s\n' "$stamp_text" > "$stamp"
echo "ONNX Runtime $ort_version with DirectML $dml_version in $out"
