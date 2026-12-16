# RFC-0016: Índices Aprendidos (RMI — Recursive Model Index) sobre SSTables (`michi-storage`) — S28

- **Estado**: Implemented
- **Slice**: S28 (Ciclo G · Lo inagotable y camino a producción)
- **Crate(s)**: `michi-storage`, `michi-cli`
- **Autor**: omarPVP123131
- **Fecha**: 2026-12-16

## 1. Resumen

Implementar un **Recursive Model Index (RMI)** propio de dos niveles (Kraska et al., SIGMOD 2018) en `michi-storage` sin dependencias externas para indexar claves ordenadas en SSTables (`u64` / bytes codificados lexicográficamente). El modelo aprende la CDF empírica de las claves mediante regresión lineal exacta por mínimos cuadrados en dos etapas (modelo raíz → `B` modelos hoja) registrando las cotas de error exactas `[min_err, max_err]` por hoja, lo que garantiza **búsqueda exacta (cero falsos negativos y cero falsos positivos)** mediante predicción `O(1)` seguida de búsqueda binaria acotada en `[pred + min_err, pred + max_err]`, y comparándola contra búsqueda binaria clásica sobre el mismo conjunto de claves.

## 2. Diseño detallado

- **Modelo lineal y entrenamiento (`crates/michi-storage/src/rmi.rs`)**:
  - `LinearModel { slope: f64, intercept: f64 }` entrenado por mínimos cuadrados ordinarios (OLS) en un solo pase `O(n)` sobre pares `(key_f64, pos_f64)`.
  - `RmiIndex`:
    - Etapa 1 (raíz): proyecta `key -> bucket ∈ [0, num_models)`.
    - Etapa 2 (`num_models` modelos hoja): cada modelo aprende las claves asignadas a su bucket y registra `(min_err: isize, max_err: isize)` exactos sobre todos los puntos del bucket.
    - `lookup(&self, keys: &[u64], target: u64) -> (Option<usize>, usize)`: devuelve `(índice exacto, comparaciones realizadas)` buscando exclusivamente dentro de la ventana acotada `[pred + min_err, pred + max_err]` (con *clamping* a `0..keys.len()`).
- **Integración con SSTables y distribuciones realistas**:
  - Verificación sobre tres distribuciones de claves de SSTables (uniforme, *clustered*/sesgada y marcas de tiempo monotónicas con saltos) sobre 50.000 claves.
  - Comparación exacta de `avg_comparisons` entre `RmiIndex::lookup` y `binary_search` estándar, exigiendo 0 discrepancias en todas las búsquedas presentes y ausentes y reducción > 2x en comparaciones promedio.

## 3. Criterios de aceptación verificables

- Tests unitarios: 0 discrepancias contra `binary_search` en 50.000 claves (presentes + ausentes) sobre distribuciones uniforme, sesgada y monotónica; reducción significativa de comparaciones frente a `log2(N)` y memoria de índice compacta.
- **Comando de demostración**: `michi rmi --seed 42` con `keys=50000 mismatches=0 bsearch_avg_cmps=... rmi_avg_cmps=... cmp_reduction=...x status: OK`.

## 4. Fuera de alcance

- Modo embebido C-ABI y especificación formal pública de formatos en disco (→ **S29**).
- Daemon unificado persistente `michi serve` (→ **S30**).
