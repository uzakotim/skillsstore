@echo off
setlocal enabledelayedexpansion

set "SCRIPT_DIR=%~dp0"
cd /d "%SCRIPT_DIR%"

REM Locate Python 3.10+ (prefer py launcher, fall back to python in PATH)
set "PYTHON_CMD="
where py >nul 2>&1
if %errorlevel%==0 (
    py -3.10 --version >nul 2>&1
    if !errorlevel!==0 (
        set "PYTHON_CMD=py -3.10"
    ) else (
        py -3 --version >nul 2>&1
        if !errorlevel!==0 (
            set "PYTHON_CMD=py -3"
        )
    )
)

if not defined PYTHON_CMD (
    where python >nul 2>&1
    if %errorlevel%==0 (
        set "PYTHON_CMD=python"
    )
)

if not defined PYTHON_CMD (
    echo [ERROR] Python 3.10+ not found. Please install Python 3.10 and ensure it is in PATH.
    exit /b 1
)

echo Using Python: %PYTHON_CMD%

if not exist ".venv\Scripts\python.exe" (
    echo Creating virtual environment in .venv...
    %PYTHON_CMD% -m venv .venv
    if errorlevel 1 exit /b 1
)

echo Upgrading pip...
".venv\Scripts\python.exe" -m pip install --upgrade pip
if errorlevel 1 exit /b 1

echo Installing Python requirements...
".venv\Scripts\pip.exe" install -r requirements.txt
if errorlevel 1 exit /b 1

echo Downloading spaCy model en_core_web_sm...
".venv\Scripts\python.exe" -m spacy download en_core_web_sm
if errorlevel 1 exit /b 1

echo Downloading NLTK corpora...
".venv\Scripts\python.exe" -c "import nltk; nltk.download('wordnet'); nltk.download('omw-1.4'); nltk.download('stopwords'); nltk.download('punkt')"
if errorlevel 1 exit /b 1

echo Building dockling.exe with PyInstaller...
".venv\Scripts\python.exe" -m PyInstaller --onefile --name dockling --collect-all en_core_web_sm main.py
if errorlevel 1 exit /b 1

set "TARGET_TRIPLE=x86_64-pc-windows-msvc"
if /I "%PROCESSOR_ARCHITECTURE%"=="ARM64" set "TARGET_TRIPLE=aarch64-pc-windows-msvc"

if not exist "..\src-tauri\binaries" mkdir "..\src-tauri\binaries"
move /Y "dist\dockling.exe" "..\src-tauri\binaries\dockling-%TARGET_TRIPLE%.exe"
if errorlevel 1 exit /b 1

echo dockling_backend setup complete: ..\src-tauri\binaries\dockling-%TARGET_TRIPLE%.exe
endlocal
