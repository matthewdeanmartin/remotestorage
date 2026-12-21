#!/usr/bin/env bash
set -euo pipefail
command_name="${1:?Expected add-user or reset-password}"
account_name="${2:?Expected household username}"
case "$command_name" in add-user|reset-password) ;; *) exit 2 ;; esac
read -r -s -p 'Password (at least 4 characters): ' RS_PASSWORD
printf '\n'
export RS_PASSWORD
trap 'unset RS_PASSWORD' EXIT
"${CARGO:-cargo}" run --locked -- "$command_name" "$account_name"
