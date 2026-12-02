# proyecto_rust — cómputo de dígitos de *e*

Calcula dígitos de la constante *e* con la serie de Taylor evaluada por
*binary splitting*, aritmética arbitraria propia (`BigNat`) y multiplicación
grande exacta vía NTT (Number Theoretic Transform) de 3 primos con CRT.

## Uso

```sh
cargo run --release -- <digitos> [archivo_salida] [--benchmark]
cargo run --release -- 1000000000 e_1b.txt --benchmark
```

Sin `archivo_salida` imprime a stdout. `--benchmark` imprime a stderr el
desglose por fase (binary splitting, división, conversión a base 10),
tiempo total y memoria pico (`VmHWM` de `/proc/self/status`).

### Motor GMP opcional (baseline de velocidad)

```sh
cargo run --release --features gmp -- 1000000 out.txt --benchmark --engine=gmp
```

Requiere `m4` y herramientas de build de GMP/MPFR instaladas en el sistema
(`gmp-mpfr-sys` compila GMP y MPFR desde fuente la primera vez).

## Arquitectura

- `src/bignat.rs` — `BigNat`: entero arbitrario, little-endian, limbs de
  32 bits (`u32`). Implementa `AddAssign<&BigNat>` y `Mul<&BigNat> for
  &BigNat` (mutación in-situ donde es posible). Despacha multiplicación a
  schoolbook (`< 64` limbs) o NTT. Conversión a decimal recursiva
  divide-y-vencerás (`to_decimal_string`), con las dos mitades convertidas
  en paralelo vía `rayon::join`.
- `src/ntt.rs` — motor de multiplicación exacta: tres primos NTT-friendly
  de 63 bits (`p = k·2^32 + 1`, con raíz de orden 2^32 verificada), tres
  transformas en paralelo (`rayon::join`), reconstrucción exacta por
  Garner/CRT. Sin punto flotante en ningún punto de la convolución.
- `src/division.rs` — división grande vía reciproco de Newton-Raphson
  (precisión doblando cada iteración) + un bucle de corrección acotado que
  absorbe cualquier error residual del reciproco, de forma que la
  corrección del algoritmo nunca depende de que el número de "guard limbs"
  esté perfectamente calculado.
- `src/gmp_engine.rs` *(feature `gmp`)* — wrapper delgado sobre `rug`/GMP,
  usado solo como baseline de velocidad de referencia.
- `src/main.rs` — `binary_split`, CLI, fases de benchmarking.

## Tests

```sh
cargo test --release
```

11 tests: multiplicación NTT vs. schoolbook, división vs. referencia
(`num-bigint`, casos aleatorios), y exactitud de los dígitos de *e* contra
valores de referencia calculados independientemente en Python
(`decimal`), a 100, 1 000 y 100 000 dígitos (fixtures en `tests/fixtures/`).

## Benchmarks medidos

| Dígitos | Binary Split | División (Newton) | Conversión Base 10 | Total | Memoria pico |
|---|---|---|---|---|---|
| 1 000 000 (antes del fix de paralelismo) | 19.9 s | 94.0 s | 442.9 s | 556.7 s | ~50 MB |
| 1 000 000 (actual) | 9.2 s | 42.9 s | 61.2 s | **113.2 s** | ~49 MB |
| 10 000 000 | 98.4 s | 422.1 s | 766.6 s | **1287.0 s** (21.5 min) | ~396 MB |

Hardware de referencia: 8 núcleos, `target-cpu=native`, `lto=fat`,
`codegen-units=1` (ver `Cargo.toml` / `.cargo/config.toml`).

El "antes" existía porque la conversión a decimal dividía el número
recursivamente en dos mitades independientes pero las convertía en serie;
cambiarlo a `rayon::join` dio ~7.2× en esa fase y ~4.9× en el total, sin
cambiar el resultado (verificado byte a byte).

El salto de 1M a 10M dígitos (10× más dígitos) tomó 11.4× más tiempo total,
consistente con la complejidad esperada O(n log n) de la NTT y la
profundidad logarítmica extra de la recursión de binary-split/conversión.
La corrección a 10M dígitos no se validó contra una referencia Python
independiente (demasiado lento de generar); se apoya en que el mismo código
ya pasó la validación byte a byte contra Python a 100 000 dígitos y en las
pruebas aleatorias de NTT/división a nivel de unidad.

## Limitaciones conocidas (simplificaciones deliberadas)

- `ntt::mulmod` usa una reducción `u128` directa (una división de 128 bits
  por butterfly). Si el profiling muestra que la NTT es el cuello de
  botella a escala de 10^9 dígitos, el siguiente paso es Montgomery o
  Barrett por primo.
- Las tablas de *twiddle factors* de la NTT se recalculan en cada llamada
  en vez de cachearse por longitud de transformada.
- No hay *arena*/*thread_local* de buffers: cada multiplicación/NTT asigna
  sus propios `Vec`. El allocator del sistema ya maneja razonablemente bien
  el patrón de asignación/liberación repetida; conviene revisar solo si el
  profiling muestra presión real de allocator.
