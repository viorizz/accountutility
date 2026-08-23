# Single source of truth for the packaging scripts. Dot-source it:
#   . (Join-Path $PSScriptRoot 'product.ps1')
$ProductName    = 'accountutility'                 # exe / moniker / winget package name
$ProductDisplay = 'Account Utility'
$ProductRepo    = 'viorizz/accountutility'                 # GitHub owner/repo
$ProductOwner   = 'viorizz'
$ProductDesc    = 'A terminal account switcher for Windows: swap Steam, Epic Games and Discord sessions in seconds, no credentials stored.'
$ProductTags    = @('account', 'discord', 'epic', 'rust', 'steam', 'switcher', 'tui')
$ProductExe     = "$ProductName.exe"
$WingetId       = "$ProductOwner.$ProductName"
