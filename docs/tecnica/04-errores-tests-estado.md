# kernel-drivers — errores, tests y estado

Volver al [índice](../tecnica.md).

## 1. Errores y estilo

- Código de kernel sin `unwrap`/`expect`; los tests sí pueden usarlos.
- Errores de dominio: `KernelError` en todas las APIs y errores tipados por
  controlador (`VirtioError`, `NvmeError`, `E1000eError`), con `From` hacia
  `KernelError` en la frontera del kernel.
- Sin `todo!`/`unimplemented!`: lo no implementado se representa con tipos y
  métodos que devuelven `NotSupported` o con esqueletos sin efectos.
- Nombres `PascalCase`/`snake_case`/`SCREAMING_SNAKE`; comentarios técnicos en
  inglés y documentación en español.
- Estructuras ABI con `#[repr(C)]` y tests de `size_of`/`offset_of!`.

## 2. Tests de host

Auditoría de neutralidad (2026-12-29): los protocolos de hardware no
cambiaron; los drivers HID/virtio/PS2 emiten eventos neutrales y las tablas
HID→evdev Linux, la uAPI evdev y la política `/lib/firmware` viven en
`repos/abi-linux`; `FirmwarePaths` tiene default neutral sin raíces. La suite
sigue cubriendo **406 tests**:

- PCI: parseo/formato BDF, entradas malformadas, clases, BARs, codificación
  del address legacy con bit de enable/truncación, rechazo de offsets o
  alineaciones inválidas, walker de capabilities (ciclos, límites, ids) y
  sondeo/decodificación de BARs de 32/64 bits e I/O.
- ACPI base (15): RSDP v1/v2, firma/checksums/longitudes corruptas, cabecera
  de tabla, MADT con entradas locales/IOAPIC/override/NMI/x2APIC y entradas
  malformadas, MCFG con dos asignaciones y longitud/alineación inválidas,
  FADT con reset/power, tamaño ACPI 1.0 y direcciones DSDT/X_DSDT, helpers de
  firma.
- ACPI `dmar` (10): DMAR de uno y dos DRHD, RMRR/ATSR, scopes, tipos
  desconocidos, checksum/firma/width inválidos, estructuras truncadas o por
  debajo de su tamaño mínimo, device scopes que salen de su padre, overflow de
  `u16` y límite de unidades.
- ACPI `tables` (8): XSDT y RSDT, FACP/DSDT/SSDT/DMAR, preferencia X_DSDT con
  fallback al DSDT de 32 bits y al DSDT del root, tablas ausentes/corruptas,
  DMAR corrupto, root corrupto/desbordado/ausente, tope de SSDT y `TableRef`.
- ACPI `tpm2` (8): tabla CRB rev 4 con log, rev 1 sin trailer, tablas
  cortas/truncadas/firma/checksum, control nulo/desalineado, start method
  desconocido conservado, TIS/CRB ACPI, descubrimiento XSDT y ausencia/corrupción.
- TPM2 (12): mock CRB de 4 KiB con clock inyectado; camino feliz de PCR_Extend
  y PCR_Read, timeouts de cmdReady/start, tope de polls con reloj congelado,
  localidad denegada, `tpmRegValidSts`/`tpmIdle`, tamaños de respuesta, buffer
  del caller pequeño, fallback de buffers, bounds/overflow, comando grande o
  malformado, `TPM_RC`, stub TIS y bytes wire de Startup/GetCapability/
  PCR_Read/PCR_Extend.
- Virtio: tamaño/offsets de descriptor y anillos, layout de cola, validación
  de tamaño, alineación y solape, layout de `VirtioBlkReqHeader` y constantes
  de `virtio::ninep` (IDs PCI, subtipo, `F_MOUNT_TAG`, offsets del tag y
  `MAX_TAG_BYTES`).
- Virtio PCI: offsets/IDs legacy, features, capacidad low/high, selección de
  cola antes de size/PFN, status/ISR/notify y ventana desplazada por
  `io_base`, todo con `MockPortIo`.
- NVMe: layout de comando/completion, codificación LE, PRP1/PRP2/PRP list,
  comandos READ/WRITE/FLUSH, doorbells, phase bit, timeout y mapeo de errores.
- e1000e: layout de descriptores y DMA, IDs PCI, reset con self-clear simulado,
  MAC/AV, programación de RCTL/TCTL/RFCTL y rings, ownership y writeback TX,
  cola llena, wrap TX/RX, errores de descriptor RX, fragmentos, desbordes,
  longitudes inválidas, link, bits de `STATUS` y mapeo de errores.
- Virtio PCI moderno: decodificación de capabilities, BARs de 64 bits,
  secuencia de negociación de features, programación de cola/notify, ISR,
  reset y device config de 64 bits con dos accesos de 32 bits.
- Virtio-gpu 2D: tamaños/offsets de la cabecera y de cada comando/respuesta,
  encoder little-endian, validación de `used_len`/tipo/error/fence/payload,
  pitch 32bpp, IDs y scanouts, backing partido, ciclo create/attach/flush/
  set_scanout/destroy, rollback por error, timeout/busy y mock con fallos
  (`ResponseType`, `UsedLenDelta`, `WrongFence`, `NoCompletion`).
- Virtio-input: layout LE de 8 B y valor negativo, buffers truncados/malformados,
  `decode_events` sin entrega parcial, config `ID_NAME`/`EV_BITS`/`ID_DEVIDS`/
  `ABS_INFO` con límites, secuencia `ACK`→`FEATURES_OK`→`DRIVER_OK`, rechazo de
  features, lotes `SYN_REPORT`, `SYN_DROPPED`, `pending_batch`, filtrado de
  `REPEAT` sin `F_REPEAT`, drops del sink y IDs PCI/`DEVICE_ID` observados en
  QEMU.
- NVMe: tamaño 64 de comando y offsets, completion de 16 bytes y decodificación
  de estado, Identify Controller de 4096 bytes, cursores de cola.
- xHCI: TRB de 16 bytes, offsets, tipo/ciclo, anillo con vuelta de ciclo.
- Driver: match de identidad y validación de recursos.
- Hardware P0 (2026-12-19): PCIe ECAM, enumeración recursiva/BARs, MSI,
  ACPI IRQ/EC/power, AHCI/SATA, i8042/PS2, firmware, USB/HID/BOT/hub/CDC, HDA,
  r8169, NICs y codec SGL NVMe.

Comandos:

```bash
cargo test -p kernel-drivers --offline
cargo check -p kernel-drivers --target x86_64-unknown-none --offline
cargo clippy -p kernel-drivers --target x86_64-unknown-none --offline -- -D warnings
```

Resultado esperado: 406 tests OK, `check` y `clippy` limpios (los avisos de
workspace sobre dependencias no usadas provienen del `Cargo.toml` raíz, que no
se modifica desde esta crate).

`src/acpi.rs` tiene 1301 líneas y supera el límite duro de 800 del estándar 19
§2.1. Sigue pendiente dividirlo en `acpi/` (`rsdp`, `header`, `madt`, `mcfg`,
`fadt`, `tests`), como se detalla en `estructura.md`; las tablas nuevas ya
están fuera, en `acpi/tables.rs`, `acpi/dmar.rs` y `acpi/tpm2.rs`, y cada
parser mantiene sus tests en `<tabla>_tests.rs` para no acercarse al límite.

## 3. Estado y próximos pasos

Implementado: modelo de dispositivo y `PortIo`, PCI BDF/clases/BARs/contrato
config, walker de capabilities, BARs de 64 bits, ECAM y enumeración recursiva
de PCIe, MSI/MSI-X, transporte PCI legacy `0xCF8/0xCFC`, virtio split-ring y
validación de cola, protocolos virtio-blk, virtio-net y virtio-9p (constantes y
layouts), transporte virtio PCI legacy sobre `PortIo`, transporte virtio PCI
moderno (features de 64 bits, una cola split, notify/ISR/device config), ABI
NVMe, controlador NVMe por polling, controlador e1000e/82574L por polling
(reset, MAC, legacy rings, TX/RX, errores), AHCI/SATA, i8042/PS2, HDA, r8169,
firmware, USB/HID/BOT/hub/CDC, TRB y cursor de anillo xHCI, RSDP/cabecera ACPI,
recorrido XSDT/RSDT con inventario FACP/DSDT/SSDT, DMAR (DRHD/RMRR/ATSR) y TPM2
(trailer de log rev >= 4), MADT, MCFG y FADT con checksum, ACPI IRQ/EC/power,
AML mínimo, el bloque virtio-gpu (protocolo, codec, bookkeeping y driver de
polling), el bloque virtio-input (codec LE, config, features, polling, sink y
mock) y la base TPM2 (transporte MMIO seguro, CRB por polling con deadline,
stub TIS honesto y codecs big-endian de Startup, GetCapability, PCR_Read y
PCR_Extend SHA-256). Los drivers reales de virtio-net y virtio-9p y sus tests
de layout viven en `repos/services/src/{virtio_net.rs,virtio_9p.rs}` (con la
pila neutral `repos/net/src/stack.rs` y el cliente 9P en
`repos/fs/src/ninep.rs`); el adaptador `NetDevice` de e1000e, la enumeración
PCI, el bus master y el smoke QEMU están integrados en
`repos/services/src/` y `repos/kernel/src/init.rs`
(`repos/services/src/e1000e.rs`, `repos/services/src/net.rs`,
`repos/tests/qemu/e1000e-smoke.py`). La integración F5 corrigió `STATUS.LU`
(bit 1) y la base `TDBAL0/TDBAH0` (`dma.phys + 0x100`). La integración de
`VirtioGpu2D` con el transporte moderno, el backing DMA y `/dev/dri`
(`repos/services/src/virtio_gpu.rs`, `repos/services/src/drm/virtio.rs`), y el
glue de virtio-input (split-ring, DMA, `/dev/input/eventN`,
`read`/`poll`/`EVIOCGNAME`/`EVIOCGBIT`) viven en
`repos/services/src/input/` y `repos/abi-linux/src/dispatch/io/input/`; AHCI y
PS/2/i8042 ya están integrados como fallback en
`repos/services/src/{ahci.rs,input/ps2.rs}`.

Pendiente:

1. Cablear INTx/IOAPIC (`acpi/irq.rs`) en `repos/services`/composición para
   dispositivos sin MSI/MSI-X; ECAM, enumeración, MSI y MSI-X ya están
   implementados.
2. Virtio-mmio, MSI-X/IOMMU y notificaciones con colas reales; integrar
   `LegacyVirtioPci` y `ModernVirtioPci` con `VirtioDevice`; virtio-fs sigue
   pendiente. Los drivers reales de red/9p están en `repos/services/src/`.
3. Virtio-input: cola 1/LEDs y timer de repeat; la cola 0, DMA y el glue de
   `/dev/input/eventN` ya están integrados en `repos/services`; la uAPI evdev
   (`input_event`, `EVIOC*`, tablas HID→evdev) vive en `repos/abi-linux`.
4. NVMe: cablear el codec SGL en la ruta viva, varios namespaces, varios
   comandos en vuelo y liberación de DMA; controlador, MSI-X e IOMMU ya están.
5. xHCI: hubs, varios dispositivos, hot-plug y liberación de DMA; el
   controlador y el teclado boot con MSI-X/IRQ ya están integrados.
6. AHCI: varios puertos, NCQ y hotplug; PS/2: extensiones del protocolo y
   hotplug.
7. HDA/firmware/r8169/energía: adaptadores en `repos/services` (`/dev/snd/*`,
   `FirmwarePaths` neutral + sysfs/uevent con la política Linux `/lib/firmware`
   en `repos/abi-linux`, probe PCI/`NetDevice`, SCI/sysfs/input).
8. VT-d: ATS/PRI y RMRR efectivo pendientes; el aislamiento DMA estricto por disposición ya está implementado en services (dominios privados, context tables por bus, faults, RMRR/ATSR); el passthrough,
   interrupt remapping, dominios por BDF y fault records ya están activos.
9. TPM2: TIS (start method 6), TPM 1.2, `/dev/tpmrm0`, log TCG2/`tpm_event_log`,
   sellado/atestación; CRB, PCR 16 y `/dev/tpm0` ya están integrados.
10. Ampliación del intérprete AML (`_PRT` completo, Embedded Controller, power
    resources) o ACPICA.
11. Fuzzing de descriptores/rings, pruebas QEMU adicionales de virtio/NVMe/
    xHCI/e1000e/TPM y validación en hardware físico.
