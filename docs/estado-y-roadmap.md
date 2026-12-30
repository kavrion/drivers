# Estado y roadmap

Detalle canónico: [tecnica/04-errores-tests-estado.md](tecnica/04-errores-tests-estado.md).

> **Actualización 2026-12-29:** auditoría de documentación tras la pasada de
> extracción/neutralización. El código y los protocolos de hardware (virtio,
> PCIe, NVMe, xHCI, AHCI, HDA, etc.) se mantienen; `input.rs`/`xhci/hid.rs`
> emiten códigos neutrales (`kernel_gfx::input`), `FirmwarePaths` tiene default
> neutral sin raíces y las tablas HID→evdev Linux, la uAPI evdev y la política
> `/lib/firmware`/updates/sysfs viven en `repos/abi-linux`. La suite sigue en
> **406 tests de host**. Los apartados fechados siguientes se conservan como
> registro histórico.

## Cierre F5 software (2026-12-12)

- VT-d real en `src/vtd.rs`: root/context tables, SLPT de 48 bits con hojas de
  4 KiB y 2 MiB, `program_passthrough`, fault records, invalidación IOTLB por
  QI y tests host. `repos/services/src/iommu.rs` lo activa sobre RAM antes de
  los drivers; `nvme-smoke.py` con `IOMMU_DEV=1` valida DMA traducido.
- MSI-X en `src/pci/msix.rs`: capability, tabla/PBA con accesos de 32 bits,
  mensajes x86 y programación de vectores. e1000e (0x50), NVMe (0x51) y xHCI
  (0x52) usan MSI-X con IRQ real y sus smokes exigen `msix=1` e `irq>0`.
- VT-d IR: `IrtEntry`, `enable_interrupt_remapping`, handles MSI, IRTA/IRE y
  `identity_for_sid`/`program_device_domain`; `iommu-ir-smoke.py` valida
  `intremap=on` y dominios por BDF. **Actualización 2026-12-30:** el
  aislamiento estricto de rangos DMA está implementado en
  `repos/services/src/iommu.rs` (`restrict_device_dma_areas`) para e1000e,
  NVMe y xHCI antes de habilitar bus master; `program_device_domain` clona la
  context table por bus cuando es compartida, hay polling de fault records con
  throttling en el timer, log de RMRR/ATSR y pruebas manuales xHCI/NVMe con
  `intel-iommu` (dominos `ranges=1/3`, sin faults).
- AML mínimo en `src/acpi/aml.rs`: namespace, `Name`/`Scope`/`Device`/`Method`,
  `Package`/`Buffer`/integers, evaluador acotado y `\_S5`; el kernel hace
  poweroff ACPI (`reboot(2)` y builtin `poweroff`) y el smoke AML lo verifica.
- 406 tests host y clippy limpio.

## Estado

- Modelo de dispositivo y recursos acotados: implementado.
- PCI: direcciones, clases, BARs, contrato de config space, transporte legacy
  `0xCF8/0xCFC`, ECAM (`pci/ecam.rs`), enumeración recursiva
  (`pci/enumerate.rs`), MSI (`pci/msi.rs`) y MSI-X (`pci/msix.rs`)
  implementados; falta cablear INTx/IOAPIC (`acpi/irq.rs`) en
  `repos/services`/composición para dispositivos sin MSI/MSI-X.
- Virtio: geometría split-ring, validación de colas, protocolos virtio-blk,
  virtio-net y virtio-9p (solo constantes/layout), transporte PCI legacy sobre
  `PortIo` y transporte PCI moderno sobre `kernel_core::mmio::MmioRegion`
  (features de 64 bits, una cola split, notify/ISR/device config). Los drivers
  reales de virtio-net y virtio-9p viven en
  `repos/services/src/{virtio_net.rs,virtio_9p.rs}` (la pila neutral de red en
  `repos/net/src/stack.rs`); aquí no hay DMA ni MSI-X. virtio-mmio, IOMMU y
  notificaciones MSI-X siguen pendientes; virtio-fs no está implementado.
- Virtio-gpu 2D: protocolo de la cola de control, codec, bookkeeping y driver
  de polling implementados y testeados en host; el adaptador de la cola, el
  backing DMA y la exposición `/dev/dri` se conectan desde
  `repos/services/src/{virtio_gpu.rs,drm/virtio.rs}`, `repos/abi-linux` y
  `kernel-gfx`. Sin 3D/virgl, cursor, blobs ni interrupciones.
- Virtio-input: codec LE, selectores de config, negociación de features,
  polling con lotes `SYN_REPORT`, filtrado de repeat y mock de host; el sink
  entrega `kernel_gfx::input::InputEvent` neutral (sin layout Linux). Sin
  semántica rel/abs, cola 1/LEDs ni timer de repeat. El glue de split-ring,
  DMA y `/dev/input/event0` está en `repos/services/src/input/`; la uAPI
  evdev (`input_event` 24 B, `read`/`poll`/`EVIOC*`) en
  `repos/abi-linux/src/dispatch/io/input/`.
- NVMe: ABI de comando/completion y controlador completo por polling: reset,
  AQA/ASQ/ACQ, doorbells, Identify Controller/Namespace, Create I/O CQ/SQ,
  PRP1/PRP2/PRP list, read/write/flush y errores tipados; su DMA pasa por el
  IOMMU y usa MSI-X estable (vector 0x51, CQ única con IEN y reintento de
  CQE torn) con polling de respaldo. El codec SGL existe en `nvme/sgl.rs` pero
  no está cableado en la ruta viva.
- e1000e (Intel 82574L): controlador completo por polling con BAR0 MMIO,
  reset, MAC de RAL0/RAH0, `RFCTL.EXTEN` limpio, rings legacy de 16 B,
  descriptores de 16 B, 16 buffers RX/TX, `transmit` asíncrono, `receive`/
  `poll` con reciclado, `service` de TX/link, errores tipados y una región DMA
  de 66 KiB. MSI-X habilitado (vector 0x50, IVAR/EIAC/IAME y tabla en BAR3) con
  contador de IRQ; sin VLAN, offloads, EEPROM/PHY ni varias colas. El adaptador
  `NetDevice`, el bus master PCI y el smoke QEMU viven en
  `repos/services/src/e1000e.rs`, `repos/services/src/net.rs` y
  `repos/tests/qemu/e1000e-smoke.py`.
- xHCI: TRB, cursores de anillo (`Ring`/`TrbRing`), controlador completo por
  polling (reset, command/event rings, ERST, DCBAA y scratchpads, Enable
  Slot/Address Device/Evaluate Context/Configure Endpoint, transferencias de
  control, puerto root y teclado boot HID de 8 B). El kernel añade MSI-X
  (vector 0x52) e IRQ real; un solo teclado, sin hubs/streams/isochronous.
- ACPI/TPM2: RSDP v1/v2, cabecera de tabla, recorrido acotado XSDT/RSDT,
  inventario FACP/DSDT/SSDT (`AcpiTables`), MADT, MCFG, FADT, DMAR (VT-d) con
  DRHD/RMRR/ATSR y device scopes, y tabla `TPM2`, todo host-testeable.
  Intérprete AML mínimo (`acpi/aml.rs`) para `\_S5`, `_CRS`, `_PRT` y `_DSM`;
  VT-d real (`repos/drivers/src/vtd.rs` + `repos/services/src/iommu.rs`) con
  dominio identidad, interrupt remapping, dominios por BDF, fault records e
  invalidación IOTLB. Aislamiento DMA estricto implementado en services (e1000e/NVMe/xHCI, dominios por bus, faults, RMRR/ATSR); ATS sigue pendiente. La base TPM2
  (`repos/drivers/src/tpm2/`) se integra en `repos/services/src/tpm.rs` con CRB
  polling, PCR 16 y `/dev/tpm0`.
- El controlador NVMe usa MMIO y DMA reales a través de `MmioAccess` y
  `NvmeDma`; el kernel aporta `MmioRegion`/`DmaBuffer`, MSI-X (vector 0x51) e
  IOMMU. El codec SGL existe en `nvme/sgl.rs` sin uso en la ruta viva; siguen
  pendientes su cableado, varios namespaces y liberación de DMA.
- AHCI/SATA está integrado en `repos/services/src/ahci.rs` e
  `repos/kernel/src/init.rs` (composición) (`/dev/sdaN` con
  read/write/flush); faltan varios puertos, NCQ y hotplug. PS/2/i8042 está
  integrado como fallback en `repos/services/src/input/ps2.rs` (eventos
  neutrales; uAPI evdev en `repos/abi-linux`); faltan extensiones del protocolo
  y hotplug. HDA, firmware, r8169 y energía/sensores tienen
  modelos/controladores host-testeables, con adaptadores de `repos/services`
  pendientes.
- La suite de host suma **406 tests**: incluye el cierre P0 de hardware del
  2026-12-19 (PCIe ECAM/enumeración/MSI, ACPI IRQ/EC/power, AHCI, i8042,
  firmware neutral, USB/HID/BOT/hub/CDC, HDA, r8169, NICs y codec SGL NVMe),
  además de ACPI XSDT/RSDT, FADT/DSDT, DMAR, TPM2, xHCI/e1000e, VT-d/IR,
  MSI-X, AML, NVMe/xHCI MSI-X, entrada neutral HID→`kernel_gfx::input` y
  `FirmwarePaths` inyectable (default sin `/lib/firmware`; política Linux en
  `repos/abi-linux`).
  `src/acpi.rs` (1298 líneas) sigue pendiente de dividir según `estructura.md`;
  las responsabilidades nuevas viven en `acpi/tables.rs`, `acpi/dmar.rs`,
  `acpi/tpm2.rs`, `acpi/aml.rs`, `acpi/irq.rs`, `acpi/ec.rs` y
  `acpi/power.rs`.

## Próximos pasos

1. Cablear INTx/IOAPIC (`acpi/irq.rs`) en `repos/services`/composición para
   dispositivos sin MSI/MSI-X; ECAM, enumeración PCI, MSI y MSI-X ya están
   implementados.
2. Completar virtio-pci: virtio-mmio y virtio-fs; integrar `LegacyVirtioPci` y
   `ModernVirtioPci` con `VirtioDevice`. Los protocolos `virtio::net` y
  `virtio::ninep` ya existen; el `MmioMapper` real, la DMA y los drivers de
  red/9p son de `repos/services/src/`.
3. `VirtioGpu2D` y virtio-input ya están integrados con el kernel; quedan
   virtio-gpu sin 3D/virgl/cursor/blobs y virtio-input sin cola 1/LEDs/repeat.
4. NVMe: cablear el codec SGL en la ruta viva, más namespaces, varios comandos
   en vuelo y liberación de DMA.
5. AHCI: varios puertos, NCQ y hotplug; PS/2: extensiones del protocolo y
   hotplug. e1000e ya está integrado con MSI-X (0x50), IRQ y `NetDevice`.
6. HDA/firmware/r8169/energía: adaptadores en `repos/services` (`/dev/snd/*`,
   `FirmwarePaths` neutral + sysfs/uevent con la política Linux `/lib/firmware`
   en `repos/abi-linux`, probe PCI/`NetDevice`, SCI/sysfs/input).
7. Ampliar xHCI: hubs, varios dispositivos y hot-plug; `repos/services` ya usa
   MSI-X (0x52) e IRQ sobre un teclado boot en un puerto root.
8. ATS/PRI y RMRR efectivo pendientes en VT-d; el aislamiento DMA estricto por dispositivo está implementado en services (e1000e/NVMe/xHCI); el passthrough
   identidad, interrupt remapping y dominios por BDF ya están activos.
9. TPM2: TIS/TPM 1.2, `/dev/tpmrm0`, log TCG2/`tpm_event_log` y sellado;
   CRB, PCR 16 y `/dev/tpm0` ya están integrados en
   `repos/services/src/tpm.rs`.
10. Extraer el intérprete AML a una librería propia cuando crezca (`_PRT`
    completo, Embedded Controller, power resources).
11. Tests de fuzz para descriptores/rings, pruebas QEMU de virtio/NVMe/e1000e/
    xHCI/TPM y validación en hardware físico.

## Cierre P0 hardware (2026-12-19)

Añadidos y probados en host (406 tests en `kernel-drivers`): PCIe ECAM desde
MCFG (`pci/ecam.rs`), enumeración recursiva con puentes/multifunción y
reasignación de BARs 32/64 bits (`pci/enumerate.rs`), MSI y asignador de
vectores (`pci/msi.rs`), enrutado ACPI/I/O APIC/`_PRT` (`acpi/irq.rs`), EC
ACPI (`acpi/ec.rs`), tablas de energía/batería/brillo/thermal/cpufreq/idle
(`acpi/power.rs`), alarmas RTC (`rtc.rs`), AHCI/SATA (`ahci/`), i8042/PS2
(`i8042.rs`), firmware loader con uevent/sysfs (`firmware.rs`), descriptores
USB/HID/BOT/hub/CDC (`usb/`), HDA básico con reproducción PCM (`hda/`),
r8169 mínimo (`r8169.rs`) y tablas NIC/Wi-Fi (`nic.rs`), más codec SGL NVMe
(`nvme/sgl.rs`). `repos/services/src/acpi.rs` expone `PciAccess` (ECAM
perezoso, fallback legacy) y `nvme`/`e1000e`/`xhci`/`iommu` de
`repos/services/src/` enumeran toda la jerarquía PCI. La matriz mínima de
equipos, la política de no soportados y el cableado pendiente en
`repos/kernel/src/init.rs` y `repos/services/src/` están en
[`hardware-soportado.md`](hardware-soportado.md).
