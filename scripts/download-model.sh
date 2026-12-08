#!/usr/bin/env bash
# Downloads a whisper.cpp ggml model into murmur's data folder, pinned to a Hugging Face
# commit and checked against its SHA-256 (keep in step with core/src/models.rs).
# Usage: scripts/download-model.sh [model]   (default: large-v3-turbo-q5_0)
# Other choices: base.en (142 MB, fast), small.en, large-v3-turbo (1.6 GB).
# Names outside the catalog are refused: there is no hash to check them against.
set -euo pipefail

revision="5359861c739e955e79d9a303bcbc70fb988958b1"
model="${1:-large-v3-turbo-q5_0}"
case "$model" in
  large-v3-turbo-q5_0) sha="394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2" ;;
  large-v3-turbo)      sha="1fc70f774d38eb169993ac391eea357ef47c88757ef72ee5943879b7e8e2bc69" ;;
  small.en)            sha="c6138d6d58ecc8322097e0f987c32f1be8bb0a18532a3f88f734d1bbf9c41e5d" ;;
  small)               sha="1be3a9b2063867b937e64e2ec7483364a79917e157fa98c5d94b5c1fffea987b" ;;
  base.en)             sha="a03779c86df3323075f5e796cb2ce5029f00ec8869eee3fdfb897afe36c6d002" ;;
  base)                sha="60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe" ;;
  *)
    echo "Unknown model '$model': no pinned checksum. Download it yourself into the models folder if you trust it." >&2
    exit 1 ;;
esac
case "$(uname)" in
  Darwin) dir="${MURMUR_MODELS_DIR:-$HOME/Library/Application Support/murmur/models}" ;;
  *)      dir="${MURMUR_MODELS_DIR:-${XDG_DATA_HOME:-$HOME/.local/share}/murmur/models}" ;;
esac
mkdir -p "$dir"
file="$dir/ggml-$model.bin"
if [[ -s "$file" ]]; then
  echo "Already there: $file"
  exit 0
fi
url="https://huggingface.co/ggerganov/whisper.cpp/resolve/$revision/ggml-$model.bin"
echo "Downloading $url"
curl -fL --progress-bar -o "$file.part" "$url"
actual=$(shasum -a 256 "$file.part" | awk '{print $1}')
if [[ "$actual" != "$sha" ]]; then
  rm -f "$file.part"
  echo "Checksum mismatch for $model: expected $sha, got $actual. Download deleted." >&2
  exit 1
fi
mv "$file.part" "$file"
echo "Saved $file"
echo "If this isn't the default model, set model = \"$file\" in the config (target/release/murmur-cli config-path, or in Settings > Speech)."
