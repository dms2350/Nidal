#Requires -RunAsAdministrator
<#
  Crea una VM de Hyper-V con Debian 13 y virtualización anidada para probar Nidal
  en una máquina limpia (Nidal necesita /dev/kvm dentro de la VM).

  Uso (PowerShell como administrador):
    .\scripts\hyperv-test-vm.ps1 -Iso C:\ruta\debian-13.x.y-amd64-netinst.iso
#>
param(
    [Parameter(Mandatory)] [string] $Iso,
    [string] $Name = "nidal-test",
    [string] $Dir = "$env:USERPROFILE\Documents\Nidal-vm",
    [int] $Cpus = 4,
    [int] $MemoryGB = 4,
    [int] $DiskGB = 40,
    [string] $Switch = "Default Switch"
)
$ErrorActionPreference = "Stop"

if (-not (Test-Path $Iso)) { throw "No existe la ISO: $Iso" }
if (Get-VM -Name $Name -ErrorAction SilentlyContinue) { throw "Ya existe una VM llamada '$Name'" }
if (-not (Get-VMSwitch -Name $Switch -ErrorAction SilentlyContinue)) { throw "No existe el switch virtual '$Switch'" }

New-Item -ItemType Directory -Force $Dir | Out-Null
New-VM -Name $Name -Generation 2 -Path $Dir -SwitchName $Switch `
    -MemoryStartupBytes ($MemoryGB * 1GB) `
    -NewVHDPath (Join-Path $Dir "$Name.vhdx") -NewVHDSizeBytes ($DiskGB * 1GB) | Out-Null

# Virtualización anidada: exige memoria estática.
Set-VMProcessor -VMName $Name -Count $Cpus -ExposeVirtualizationExtensions $true
Set-VMMemory -VMName $Name -DynamicMemoryEnabled $false
Set-VM -Name $Name -CheckpointType Disabled -AutomaticCheckpointsEnabled $false

# Debian arranca con Secure Boot usando la plantilla de CA de terceros de Microsoft.
Add-VMDvdDrive -VMName $Name -Path $Iso
Set-VMFirmware -VMName $Name -EnableSecureBoot On -SecureBootTemplate MicrosoftUEFICertificateAuthority `
    -FirstBootDevice (Get-VMDvdDrive -VMName $Name)

Start-VM -Name $Name
vmconnect.exe localhost $Name
Write-Host "VM '$Name' creada y arrancada desde $Iso. Sigue la instalación de Debian en la ventana de consola."
