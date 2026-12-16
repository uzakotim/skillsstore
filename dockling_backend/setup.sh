#!/bin/bash
set -e
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$SCRIPT_DIR"

if [ ! -x ".venv/bin/python" ] || ! .venv/bin/python -c "import sys; raise SystemExit(0 if sys.version_info >= (3, 10) else 1)" >/dev/null 2>&1; then
  rm -rf .venv
  python3.10 -m venv .venv
fi

.venv/bin/python -m pip install --upgrade pip
.venv/bin/python -m pip install -r requirements.txt
.venv/bin/python -m spacy download en_core_web_sm
mkdir -p nltk_data
.venv/bin/python -c "import nltk; [nltk.download(p, download_dir='./nltk_data') for p in ('wordnet', 'omw-1.4', 'stopwords', 'punkt')]"

.venv/bin/python -m PyInstaller --noconfirm --onefile --name dockling \
  --collect-all en_core_web_sm \
  --collect-all latex2mathml \
  --collect-all docling_parse \
  --collect-all rapidocr \
  --collect-all pypdfium2 \
  --collect-all pypdfium2_raw \
  --add-data "nltk_data:nltk_data" \
  main.py

ARCH="$(uname -m)"
if [ "$ARCH" = "arm64" ]; then
  TARGET_TRIPLE="aarch64-apple-darwin"
else
  TARGET_TRIPLE="x86_64-apple-darwin"
fi

mkdir -p ../src-tauri/binaries
mv -f ./dist/dockling "../src-tauri/binaries/dockling-${TARGET_TRIPLE}"
chmod +x "../src-tauri/binaries/dockling-${TARGET_TRIPLE}"
echo "dockling_backend setup complete: ../src-tauri/binaries/dockling-${TARGET_TRIPLE}"
