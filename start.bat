@echo off
setlocal EnableExtensions

title Aegis Admin and Ops Console - Launcher
cd /d "%~dp0"

set "BUILD_MODE=debug"
set "FORCE_REBUILD=0"
set "PROD_MODE=0"
set "OPEN_BROWSER=1"
set "SKIP_INSTALL=0"

:parse_args
if "%~1"=="" goto args_done
if /i "%~1"=="--release" set "BUILD_MODE=release"
if /i "%~1"=="--rebuild" set "FORCE_REBUILD=1"
if /i "%~1"=="--prod" set "PROD_MODE=1"
if /i "%~1"=="--no-browser" set "OPEN_BROWSER=0"
if /i "%~1"=="--skip-install" set "SKIP_INSTALL=1"
if /i "%~1"=="--help" goto show_help
if /i "%~1"=="-h" goto show_help
shift
goto parse_args

:show_help
echo.
echo Usage: start.bat [options]
echo.
echo Options:
echo   --release       Build and run target\release\zs-server.exe
echo   --rebuild       Force rebuilding zs-server.exe before starting
echo   --prod          Run vite build and launch with NODE_ENV=production
echo   --no-browser    Do not automatically open the browser
echo   --skip-install  Skip the npm install check
echo   --help, -h      Show this help message
echo.
exit /b 0

:args_done
if not defined PORT set "PORT=3000"
if not defined AEGIS_HTTP_BIND set "AEGIS_HTTP_BIND=127.0.0.1:8090"
if not defined AEGIS_QUIC_BIND set "AEGIS_QUIC_BIND=127.0.0.1:9000"
if not defined AEGIS_ADMIN_CONFIG set "AEGIS_ADMIN_CONFIG=config/admin.toml"
if not defined RUST_LOG set "RUST_LOG=info,sqlx=warn"

where cargo >nul 2>&1
if errorlevel 1 call :add_cargo_path

echo.
echo ==========================================================
echo   Aegis Quarantine - Admin and Ops Console Launcher
echo ==========================================================
echo   Web Console:   http://127.0.0.1:%PORT%
echo   Rust HTTP/WS:  http://%AEGIS_HTTP_BIND%
echo   Rust QUIC:     %AEGIS_QUIC_BIND%
echo   Admin Config:  %AEGIS_ADMIN_CONFIG%
echo   Log Directory: data\logs
echo   Rust Profile:  %BUILD_MODE%
echo ==========================================================
echo.

where node >nul 2>&1
if errorlevel 1 (
  echo [ERROR] Node.js was not found in PATH.
  echo Install Node.js 22+ from https://nodejs.org/ and re-run start.bat.
  goto fail
)

where npm >nul 2>&1
if errorlevel 1 (
  echo [ERROR] npm was not found in PATH.
  goto fail
)

if not exist "data" mkdir "data"
if not exist "data\logs" mkdir "data\logs"

if not exist "%AEGIS_ADMIN_CONFIG%" (
  echo [WARN] %AEGIS_ADMIN_CONFIG% was not found.
  if exist "config\admin.toml.example" (
    echo        Copy config\admin.toml.example to config\admin.toml to configure initial OVERSEER provisioning.
  )
)

if "%SKIP_INSTALL%"=="1" (
  echo [1/3] Skipping npm install check.
) else if not exist "node_modules\vite\package.json" (
  call :run_npm_install
  if errorlevel 1 goto fail
) else if not exist "node_modules\.bin\tsx.cmd" (
  call :run_npm_install
  if errorlevel 1 goto fail
) else if not exist "node_modules\ws\package.json" (
  call :run_npm_install
  if errorlevel 1 goto fail
) else (
  echo [1/3] Web console dependencies are ready.
)

set "NEED_BUILD=0"
if "%FORCE_REBUILD%"=="1" set "NEED_BUILD=1"
if /i "%BUILD_MODE%"=="release" (
  if not exist "target\release\zs-server.exe" set "NEED_BUILD=1"
) else (
  if not exist "target\debug\zs-server.exe" (
    if not exist "target\release\zs-server.exe" set "NEED_BUILD=1"
  )
)

if "%NEED_BUILD%"=="1" (
  where cargo >nul 2>&1
  if errorlevel 1 (
    echo [ERROR] Rust cargo was not found in PATH and no matching zs-server.exe exists.
    echo Install Rust from https://rustup.rs/ and re-run start.bat.
    goto fail
  )
  echo [2/3] Compiling Rust server ^(%BUILD_MODE%^)...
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
  if exist "target\release\zs-server.exe" (
    echo [2/3] Using prebuilt target\release\zs-server.exe.
  ) else (
    echo [2/3] Using prebuilt target\debug\zs-server.exe.
  )
)

if "%PROD_MODE%"=="1" (
  echo [3/3] Building production web bundle...
  call npm run build
  if errorlevel 1 (
    echo [ERROR] Web console build failed.
    goto fail
  )
  set "NODE_ENV=production"
  echo Starting production web console and supervised Rust server...
) else (
  echo [3/3] Starting web console and supervised Rust server...
)

echo.
echo Press Ctrl+C in this window to stop both the web console and Rust server.
echo Logs are persisted to data\logs\http-access.log and data\logs\rust-server.log.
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

:add_cargo_path
if exist "%USERPROFILE%\.cargo\bin\cargo.exe" set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"
exit /b 0

:run_npm_install
echo [1/3] Installing web console dependencies...
call npm install
if errorlevel 1 (
  echo [ERROR] npm install failed.
  exit /b 1
)
exit /b 0

:fail
echo.
pause
exit /b 1
