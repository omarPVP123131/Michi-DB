# Política de Seguridad

## Alcance criptográfico y honestidad técnica

**Michi DB** implementa primitivas criptográficas propias (**ChaCha20-Poly1305 RFC 8439** y rotación de claves en `michi-net::crypto`) como parte de su regla de *zero dependencies*.

- Los algoritmos están validados contra los vectores de prueba oficiales del **RFC 8439** (§2.5.2 Poly1305 y §2.8.2 AEAD) y usan comparación en tiempo constante de etiquetas de 16 bytes.
- **Aviso importante**: esta implementación **no** ha pasado una auditoría criptográfica independiente ni endurecimiento exhaustivo contra ataques de canal lateral (*side-channel*). No debe usarse en producción para datos regulados o críticos sin auditoría externa previa.

## Modelo de amenazas cubierto

- Corrupción accidental o silenciosa de disco (bit-flips en WAL, SSTables, índices, Bloom filters y `MANIFEST`): detectada por CRC32C.
- Alteración de tramas o metadatos de enrutamiento en tránsito (`from`, `to`, `seq`, `kind`): detectada por el tag Poly1305 (AAD) y doble CRC32C.
- Caídas abruptas (`SIGKILL`), escrituras partidas, particiones asimétricas y desfase acotado de relojes: cubiertos por el modelo de fallas *crash-fault*.
- **No cubierto**: fallas bizantinas (nodos maliciosos que falsifican consenso con claves válidas del clúster).

## Reportar vulnerabilidades

Si encuentras una vulnerabilidad de seguridad, corrupción silenciosa de datos o violación de invariantes de consenso/serializabilidad:

1. Si es un bug de correctitud reproducible por semilla, abre un Issue en GitHub incluyendo el comando exacto y el `--seed N`.
2. Si es un fallo de seguridad sensible, usa el canal privado de **GitHub Security Advisories** del repositorio (`Security → Advisories → Report a vulnerability`).
