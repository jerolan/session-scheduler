param([Parameter(Mandatory)][string]$Path)
$ErrorActionPreference = 'Stop'
$owner = [Security.Principal.WindowsIdentity]::GetCurrent().User
$acl = if (Test-Path -LiteralPath $Path -PathType Container) {
    [Security.AccessControl.DirectorySecurity]::new()
} else {
    [Security.AccessControl.FileSecurity]::new()
}
$acl.SetOwner($owner)
$acl.SetAccessRuleProtection($true, $false)
$acl.AddAccessRule([Security.AccessControl.FileSystemAccessRule]::new($owner, 'FullControl', 'Allow'))
Set-Acl -LiteralPath $Path -AclObject $acl
