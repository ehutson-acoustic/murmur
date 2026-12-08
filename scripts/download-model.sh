#!/usr/bin/env bash
# Downloads a whisper.cpp ggml model into murmur's data folder.
# Usage: scripts/download-model.sh [model]   (default: large-v3-turbo-q5_0)
# Other choices: base.en (142 MB, fast), small.en, large-v3-turbo (1.6 GB).
set -euo pipefail

model="${1:-large-v3-turbo-q5_0}"
case "$(uname)" in
  Darwin) dir="$HOME/Library/Application Support/murmur/models" ;;
  *)      dir="${XDG_DATA_HOME:-$HOME/.local/share}/murmur/models" ;;
esac
mkdir -p "$dir"
file="$dir/ggml-$model.bin"
if [[ -s "$file" ]]; then
  echo "Already there: $file"
  exit 0
fi
url="https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-$model.bin"
echo "Downloading $url"
curl -fL --progress-bar -o "$file.part" "$url"
mv "$file.part" "$file"
echo "Saved $file"
echo "If this isn't the default model, set model = \"$file\" in the config (target/release/murmur-cli config-path, or in Settings > Speech)."
