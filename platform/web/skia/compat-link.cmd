@echo off
if defined EMSDK_PYTHON (
  "%EMSDK_PYTHON%" "%~dp0compat-link.py" %*
) else (
  python "%~dp0compat-link.py" %*
)