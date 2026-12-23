@echo off
setlocal EnableExtensions EnableDelayedExpansion

title Aegis Quarantine - Server and Web Console
cd /d "%~dp0"

set "BUILD_MODE=debug"
set "FORCE_REBUILD=0"
set "PROD_MODE=0"
set "OPEN_BROWSER=1"

:parse_args
if "%~1"=="" goto args_done
if /i "%~1"=="--release" set "BUILD_MODE=release"
if /i "%~1"=="--rebuild" set "FORCE_REBUILD=1"
if /i "%~1"=="--prod" set "PROD_MODE=1"
if /i "%~1"=="--no-browser" set "OPEN_BROWSER=0"
if /i "%~1"=="--help" goto show_help
if /i "%~1"=="-h" goto show_help
shift
goto parse_args

:show_help
echo.
echo Usage: start.bat [options]
echo.
echo Options:
echo   --release     Build and run the Rust server in release mode
echo   --rebuild     Force rebuilding zs-server before launching
echo   --prod        Build the web console and run in production mode
echo   --no-browser  Do not automatically open the web console in a browser
echo   --help, -h    Show this help message
echo.
exit /b 0

:args_done
if not defined PORT set "PORT=3000"
if not defined AEGIS_HTTP_BIND set "AEGIS_HTTP_BIND=127.0.0.1:8090"
if not defined AEGIS_QUIC_BIND set "AEGIS_QUIC_BIND=127.0.0.1:9000"
if not defined RUST_LOG set "RUST_LOG=info,sqlx=warn"

if not exist "%USERPROFILE%\.cargo\bin" goto after_cargo_path
echo "!PATH!" | findstr /i /c:"%USERPROFILE%\.cargo\bin" >nul
if errorlevel 1 set "PATH=%USERPROFILE%\.cargo\bin;!PATH!"
:after_cargo_path

echo.
echo ========================================================
echo   Aegis Quarantine - Automated Launcher
echo ========================================================
echo   Web Console:  http://127.0.0.1:%PORT%
echo   Rust HTTP/WS: http://%AEGIS_HTTP_BIND%
echo   Rust QUIC:    %AEGIS_QUIC_BIND%
echo ========================================================
echo.

where node >nul 2>&1
if errorlevel 1 (
  echo [ERROR] Node.js was not found in PATH.
  echo Please install Node.js 22+ from https://nodejs.org/ and re-run start.bat.
  goto fail
)

where npm >nul 2>&1
if errorlevel 1 (
  echo [ERROR] npm was not found in PATH.
  goto fail
)

if not exist "data" mkdir "data"

if not exist "node_modules" (
  echo [1/3] Installing web console dependencies...
  call npm install
  if errorlevel 1 (
    echo [ERROR] npm install failed.
    goto fail
  )
) else (
  echo [1/3] Web console dependencies already installed.
)

set "RUST_BIN=target\debug\zs-server.exe"
if /i "%BUILD_MODE%"=="release" set "RUST_BIN=target\release\zs-server.exe"

set "NEED_BUILD=0"
if "%FORCE_REBUILD%"=="1" set "NEED_BUILD=1"
if not exist "target\release\zs-server.exe" (
  if not exist "target\debug\zs-server.exe" set "NEED_BUILD=1"
)
if /i "%BUILD_MODE%"=="release" (
  if not exist "target\release\zs-server.exe" set "NEED_BUILD=1"
)

if "%NEED_BUILD%"=="1" (
  where cargo >nul 2>&1
  if errorlevel 1 (
    echo [ERROR] Rust cargo was not found in PATH and no prebuilt zs-server.exe exists.
    echo Please install Rust from https://rustup.rs/ and re-run start.bat.
    goto fail
  )
  echo [2/3] Building Rust game server ^(%BUILD_MODE%^)...
  if /i "%BUILD_MODE%"=="release" (
    call cargo build --release -p zs-server
  ) else (
    call cargo build -p zs-server
  )
  if errorlevel 1 (
    echo [ERROR] Failed to compile zs-server.
    goto fail
  )
) else (
  echo [2/3] Prebuilt Rust game server detected.
)

if "%PROD_MODE%"=="1" (
  echo [3/3] Building production web bundle...
  call npm run build
  if errorlevel 1 (
    echo [ERROR] Web console build failed.
    goto fail
  )
  set "NODE_ENV=production"
) else (
  echo [3/3] Starting web console gateway and supervised Rust server...
)

echo.
echo Press Ctrl+C in this window to stop both the web app and the Rust server.
echo.

if "%OPEN_BROWSER%"=="1" (
  start "" /b cmd /c "ping -n 5 127.0.0.1 >nul && start "" http://127.0.0.1:%PORT%"
)

if "%PROD_MODE%"=="1" (
  call npm start
) else (
  call npm run dev
)

set "EXIT_CODE=%ERRORLEVEL%"
if not "%EXIT_CODE%"=="0" (
  echo.
  echo [ERROR] Server exited with code %EXIT_CODE%.
  pause
)
exit /b %EXIT_CODE%

:fail
echo.
pause
exit /b 1
