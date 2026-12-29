# Propósito, capa y licencia

Detalle canónico: [tecnica/01-modelo-y-pci.md](tecnica/01-modelo-y-pci.md)
(modelo y PCI), [tecnica/02-virtio.md](tecnica/02-virtio.md) (virtio),
[tecnica/03-nvme-xhci-acpi.md](tecnica/03-nvme-xhci-acpi.md) (NVMe, xHCI y
ACPI) y [tecnica/05-virtio-gpu.md](tecnica/05-virtio-gpu.md) (virtio-gpu).

## Propósito

`kernel-drivers` contiene los contratos, codecs y controladores
host-testeables de los drivers de hardware de kernel: modelo de
bus/dispositivo/driver, PCI/PCIe, virtio, virtio-gpu, virtio-input, NVMe,
xHCI, ACPI, VT-d y TPM2. El objetivo es fijar contratos seguros y layouts ABI
verificables sobre los que `repos/services` y la composición construyen los
drivers reales, sin `unsafe` ni crates externos.

## Capa

Segunda capa de servicios. Depende de `kernel-core` y del vocabulario neutral
`kernel-gfx::input`, y usa los errores neutrales `KernelError`/`KernelResult`
(alias de `KvError`/`KvResult` desde `kavrion-abi`), sin `errno` Linux. No
contiene `unsafe`: MMIO, DMA, port I/O e interrupciones quedan detrás de
contratos seguros en `kernel-core`/`arch`. `repos/services/src/` integra y
arranca los drivers reales y `repos/kernel` es la composición fina.

## Dependencias

```text
kernel-drivers -> kernel-core, kernel-gfx (solo vocabulario neutral de entrada)
```

Sin crates externos ni dependencia de `kernel-abi`, `repos/abi-linux` o
`abi-native`. `no_std` fuera de tests; no se necesita `alloc`.

## Workspace

Este repositorio forma parte del workspace del kernel Kavrion (package
`kernel-drivers`, repo `repos/drivers`). Los crates entre repos usan
dependencias de path hermanas (`../core`, etc.); clona el workspace completo
para compilar.

## License

Doble licencia: GPL-3.0-or-later o comercial Kavrion - X - Xscriptor. Copyright (C) 2026 Kavrion - X - Xscriptor <x@xscriptor.com>. See [`LICENSE`](../LICENSE), [`LICENSE-GPL-3.0`](../LICENSE-GPL-3.0) and [`COMMERCIAL.md`](../COMMERCIAL.md).
