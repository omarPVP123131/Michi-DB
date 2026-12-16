# RFC-0011: Motor Columnar HTAP, Compresión Propia e Índices Especializados (`michi-storage`) — S23

- **Estado**: Implemented
- **Slice**: S23 (Ciclo F · Motores y verificación)
- **Crate(s)**: `michi-storage`, `michi-cli`
- **Autor**: omarPVP123131
- **Fecha**: 2026-12-16

## 1. Resumen

Añadir al motor de almacenamiento `michi-storage` (cero dependencias externas) una capa analítica **HTAP** con almacenamiento **columnar**, tres compresores propios (**Elias-Fano** para secuencias monotónicas, **LZ4-like** basado en ventana deslizante de hash y **Dictionary + RLE** para columnas de baja cardinalidad) y tres estructuras de índice especializadas: **índice invertido full-text** (con ranking BM25), **R-tree espacial 2D** (búsquedas por *bounding box*) y **HNSW vectorial** (búsqueda aproximada de vecinos más cercanos por similitud coseno/L2).

## 2. Diseño detallado

- **Compresión (`compress.rs`)**:
  - `EliasFano`: codifica enteros crecientes en `low_bits` empaquetados + `high_bits` unarios con acceso y decodificación exacta.
  - `LzBlock`: compresor/descompresor estilo LZ4 (tokens `[lit_len:4 | match_len:4]`, tabla hash de 4 bytes) con roundtrip exacto.
  - `DictColumn`: tabla de diccionario + IDs enteros RLE/varint para columnas categóricas.
- **Almacén Columnar HTAP (`columnar.rs`)**: `ColumnStore` sincronizable desde snapshots transaccionales frescos del motor de filas, con escaneos y agregaciones columnares sin descomprimir columnas no solicitadas.
- **Índices (`indexes.rs`)**:
  - `InvertedIndex`: tokenizador ASCII, listas de *postings* con frecuencia de término y ranking **BM25**.
  - `RTree2D`: nodos con MBR (*Minimum Bounding Rectangle*) y consulta `query_bbox(min_x, min_y, max_x, max_y)` verificada contra fuerza bruta.
  - `HnswIndex`: grafo jerárquico de capas con distancias L2/coseno y búsqueda `search_knn(query, k, ef)` verificada en recall contra fuerza bruta exacta.

## 3. Criterios de aceptación verificables

- Tests unitarios: roundtrip exacto de Elias-Fano / LZ4-like / Dictionary, R-tree 100% idéntico a fuerza bruta en 500 puntos, BM25 ordenando por relevancia y HNSW recall@5 ≥ 0.9 sobre 300 vectores.
- **Comando de demostración**: `michi htap --seed 42` con ratios de compresión, métricas de índices y `status: OK`.

## 4. Fuera de alcance

- Cifrado en reposo, deduplicación, PITR, scrub continuo y cadenas tamper-evident (→ **S24**).
