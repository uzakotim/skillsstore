@echo off
setlocal enabledelayedexpansion

set "SCRIPT_DIR=%~dp0"
cd /d "%SCRIPT_DIR%"

REM Locate Python 3.10+ (prefer py launcher, then PATH commands, common install paths, and registry)
set "PYTHON_EXE="
set "PYTHON_ARGS="

call :check_python "py" "-3.10"
call :check_python "py" "-3"
call :check_python "python" ""
call :check_python "python3.10" ""
call :check_python "python3" ""

if not defined PYTHON_EXE (
    for %%V in (313 312 311 310) do (
        if exist "%LocalAppData%\Programs\Python\Python%%V\python.exe" call :check_python "%LocalAppData%\Programs\Python\Python%%V\python.exe" ""
        if exist "%ProgramFiles%\Python%%V\python.exe" call :check_python "%ProgramFiles%\Python%%V\python.exe" ""
        if exist "C:\Python%%V\python.exe" call :check_python "C:\Python%%V\python.exe" ""
    )
)

if not defined PYTHON_EXE (
    for %%R in ("HKCU\SOFTWARE\Python\PythonCore" "HKLM\SOFTWARE\Python\PythonCore") do (
        for %%V in (3.13 3.12 3.11 3.10) do (
            if not defined PYTHON_EXE (
                for /f "tokens=2*" %%A in ('reg query "%%~R\%%V\InstallPath" /ve 2^>nul ^| findstr /i "REG_SZ"') do (
                    if exist "%%~B\python.exe" call :check_python "%%~B\python.exe" ""
                )
            )
            if not defined PYTHON_EXE (
                for /f "tokens=2*" %%A in ('reg query "%%~R\%%V\InstallPath" /v ExecutablePath 2^>nul ^| findstr /i "REG_SZ"') do (
                    if exist "%%~B" call :check_python "%%~B" ""
                )
            )
        )
    )
)

if not defined PYTHON_EXE (
    if exist ".venv\Scripts\python.exe" call :check_python ".venv\Scripts\python.exe" ""
)

if not defined PYTHON_EXE (
    echo [ERROR] Python 3.10+ not found. Please install Python 3.10+ and ensure it is in PATH.
    exit /b 1
)

echo Using Python: "%PYTHON_EXE%" %PYTHON_ARGS%

if not exist ".venv\Scripts\python.exe" (
    echo Creating virtual environment in .venv...
    "%PYTHON_EXE%" %PYTHON_ARGS% -m venv .venv
    if errorlevel 1 exit /b 1
)

echo Upgrading pip...
".venv\Scripts\python.exe" -m pip install --upgrade pip
if errorlevel 1 exit /b 1

echo Installing Python requirements...
".venv\Scripts\python.exe" -m pip install -r requirements.txt
if errorlevel 1 exit /b 1

echo Downloading spaCy model en_core_web_sm...
".venv\Scripts\python.exe" -m spacy download en_core_web_sm
if errorlevel 1 exit /b 1

echo Downloading NLTK corpora...
if not exist "nltk_data" mkdir "nltk_data"
".venv\Scripts\python.exe" -c "import nltk; [nltk.download(p, download_dir='./nltk_data') for p in ('wordnet', 'omw-1.4', 'stopwords', 'punkt')]"
if errorlevel 1 exit /b 1

echo Building dockling.exe with PyInstaller...
".venv\Scripts\python.exe" -m PyInstaller --noconfirm --onefile --name dockling --collect-all en_core_web_sm --collect-all latex2mathml --collect-all docling_parse --collect-all rapidocr --collect-all pypdfium2 --collect-all pypdfium2_raw --add-data "nltk_data;nltk_data" main.py
if errorlevel 1 exit /b 1

set "TARGET_TRIPLE=x86_64-pc-windows-msvc"
if /I "%PROCESSOR_ARCHITECTURE%"=="ARM64" set "TARGET_TRIPLE=aarch64-pc-windows-msvc"

if not exist "..\src-tauri\binaries" mkdir "..\src-tauri\binaries"
move /Y "dist\dockling.exe" "..\src-tauri\binaries\dockling-%TARGET_TRIPLE%.exe"
if errorlevel 1 exit /b 1

echo dockling_backend setup complete: ..\src-tauri\binaries\dockling-%TARGET_TRIPLE%.exe
endlocal
exit /b 0

:check_python
if defined PYTHON_EXE goto :eof
set "CANDIDATE_EXE=%~1"
set "CANDIDATE_ARGS=%~2"
"%CANDIDATE_EXE%" %CANDIDATE_ARGS% -c "import sys; raise SystemExit(0 if sys.version_info >= (3, 10) else 1)" >nul 2>&1
if !errorlevel!==0 (
    set "PYTHON_EXE=%CANDIDATE_EXE%"
    set "PYTHON_ARGS=%CANDIDATE_ARGS%"
)
goto :eof
