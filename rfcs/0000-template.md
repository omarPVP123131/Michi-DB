# RFC-NNNN: <Título corto y técnico>

- **Estado**: Proposed | Approved | Implemented | Superseded
- **Slice**: SXX (Ciclo X)
- **Crate(s)**: `michi-...`
- **Autor**: Omar Palomares
- **Fecha**: YYYY-MM-DD

## 1. Resumen

Descripción en 2–4 líneas del subsistema o cambio, su propósito y su frontera exacta.

## 2. Motivación y relación con el Norte

Qué propiedad medible del Norte desbloquea este RFC y por qué se diseña así (en lugar de alternativas).

## 3. Arquitectura y grafo de dependencias

- Crate(s) nuevos o modificados.
- Dependencias internas `path` (estrictamente acíclico, **cero dependencias externas**).
- Traits compartidos y separación entre implementación simulada y real.

## 4. Diseño detallado

Estructuras de datos, máquina de estados, algoritmos y flujos principales.

## 5. Formato en disco y protocolo en red (si aplica)

Layout exacto de bytes, versionado, checksums CRC32C y compatibilidad.

## 6. Invariantes de seguridad (Safety & Liveness)

Propiedades que deben mantenerse verdaderas en todo estado y que se verifican en tests o en runtime.

## 7. Modelo de fallas

Qué pasa ante `SIGKILL`, escrituras partidas, pérdida/reordenamiento/duplicación de mensajes, particiones y clock skew.

## 8. Criterios de aceptación verificables

- Tests unitarios y de propiedades requeridos.
- **Comando de una línea** (`michi ...`) que demuestra el slice cerrado.

## 9. Fuera de alcance

Qué queda explícitamente diferido a slices posteriores para evitar *scope creep*.
