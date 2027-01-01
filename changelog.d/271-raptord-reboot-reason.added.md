- `raptord` reports once per boot why the device restarted: a kernel panic, a reason
  left by the bootloader or `raptord reboot-reason`, the hardware watchdog, a firmware
  update or a clean reboot. On by default; `[reboot] enabled = false` turns it off
  (#271)
