#!/bin/bash
# Runs build/unit/vm.test.exe on Windows, from the Windows disk: started from \\wsl$, a program this size hangs.
set -euo pipefail
cd "$(dirname "$0")"
temp=$(wslpath "$(cd /mnt/c && /mnt/c/Windows/System32/cmd.exe /c 'echo %TEMP%' </dev/null | tr -d '\r')")
mkdir -p "$temp/vm-test"
cp build/unit/vm.test.exe "$temp/vm-test/"
cd "$temp/vm-test"
exec timeout 200 ./vm.test.exe -test.timeout 180s "$@" </dev/null
