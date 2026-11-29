param([string] $Command = 'python')

$ErrorActionPreference = 'Stop'
# Get-Command can return several applications with the same name on PATH.
(Get-Command $Command -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source
