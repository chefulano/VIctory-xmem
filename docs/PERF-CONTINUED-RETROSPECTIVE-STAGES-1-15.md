# Performance Optimization Retrospective (Stages 1–15) & Stage 16+ Plan of Attack

> Branch: `feat/performance-optimizations-continued` (off `main` `f31bd1a`)  
> Machine: Ryzen 7 7800X3D, RX 7900 XT 20 GB (RDNA 3 / Navi 31), 30 GB RAM, Linux 7.3.6, Mesa RADV 26.3.1, vkd3d-proton `71cae091`, DXVK 3.1.1 `dxgi.dll`, GE-Proton11-16.  
> Workload: BuildWatch 1440p FSR 4 Quality `downtown` automated benchmark (`VICTORY_BENCH=nort BENCH_PROFILE=buildwatch VICTORY_BENCH_ROUTE=downtown BENCH_NO_RESTART=1 MUTE=1`, RT off, `30 s` warm-up skip; 2-min = `90 s` measured, 6-min = `330 s` full lap measured).  
> Reference Baseline (`f31bd1a`, `20261208-034239-nort-buildwatch`): **`41.6 FPS` avg** (`p50 = 23.5 ms`), **`29.0 FPS` 1% low** (`p99 = 34.4 ms`), `24.2 FPS` 0.1% low, `6,512 draws/f`.  
> Campaign Targets (required on **both** 2-min and 6-min `nort`, plus clean 6-min `rt` sanity check & visual parity): **`>= 46.6 FPS` avg** (`+5.0`) and **`>= 32.0 FPS` 1% low** (`+3.0`, `p99 <= 31.25 ms`).  
> Unmeasured estimates or causal projections below are marked `[inference]`.

---

## 1. Executive Summary & Measured Trajectory (Stages 1–15)

Over 15 stages (**10 kept architectural optimizations** + **5 reverted experiments** archived in `docs/tried/`), BuildWatch 1440p `downtown` performance advanced dramatically:
- **2-Min Benchmark:** **`41.6 -> 47.7 FPS` avg (`+6.1 FPS`, `+14.7%`, clearing `46.6` by `+1.1 FPS`)**, **`29.0 -> 32.7 FPS` 1% low (`+3.7 FPS`, `+12.8%`, clearing `32.0` by `+0.7 FPS`)**, `p50` `23.5 -> 20.5 ms` (`-3.0 ms`), `p99` `34.4 -> 30.6 ms` (`-3.8 ms`), draw-normalized `@ 6,500 draws/f` `24.35 -> 20.40 ms` (**`41.1 -> 49.0 FPS`, `+7.9 FPS`!**).
- **6-Min Full-Lap Benchmark:** **`50.1 FPS` avg** (clearing `46.6` by `+3.5 FPS`, draw-normalized `@ 6,500 draws/f` `49.21 FPS`, heavy `6–8k / 8–10k / 10–12k` draw buckets `48.0 / 43.9 / 39.8 FPS`), **`31.6 FPS` 1% low** (`p99 = 31.7 ms`, up `+1.1 FPS` from Stage 13's `30.5 FPS` and **just `0.4 FPS` / `0.45 ms` shy of the `32.0 FPS` / `31.25 ms` full-lap target!**), `0` errors, `0` GPUVM faults, `0` pipeline misses, `0` frames `>= 100 ms`, spotless visuals across VRC #1, VRC #2, and VRC #3.

| Stage | Status | Run ID | Dur | Avg FPS | 1% Low (`p99 ms`) | Draws/f | Norm `@6.5k` (FPS) | Key Mechanism / Outcome |
| :--- | :--- | :--- | :---: | ---: | ---: | ---: | ---: | :--- |
| **Baseline (`f31bd1a`)** | Ref | `034239` | 2m | `41.6` | `29.0` (`34.4`) | `6,512` | `41.1` (`24.35 ms`) | Reference `main` baseline |
| Stage 1 | Reverted | `045552` | 2m | `39.3` | `24.2` (`41.3`) | — | regressed | `HostList::prelude` split + redundant ctx-reg dedup hurt |
| Stage 2 | Reverted | `050647` | 2m | `39.1` | `26.7` (`37.5`) | `7,290` | regressed | Enhanced Barriers on `COPY`/`CLEAR_UAV` triggered heavier RADV transfer flushes |
| Stage 3 | Reverted | `055403` | 2m | `38.3` | `25.8` (`38.8`) | `6,999` | regressed | Per-lookup branches shattered SMEM clauses; interleaved WC writes blew `prep` (`+2.8 ms`) |
| **Stage 4** | **Kept** | `062013` | 2m | **`43.9`** | `28.7` (`34.8`) | `6,802` | `~44.3` | `WIDE` loads, zero-branch pre-decoded buffers & direct texture slots, L1 WC burst (`+2.3` avg) |
| Stage 5 (+ VRC #1) | Reverted | `070003` | 2m | `42.0` | `28.7` (`34.8`) | `6,627` | regressed | Dynamic `SetMeshOutputCounts` inserted `s_waitcnt expcnt(0)` + extra `s_barrier`; found quad PSO misses |
| **Stage 6** | **Kept** | `073736` | 2m | **`46.5`** | **`30.6`** (`32.7`) | `6,246` | `44.6` (`22.42 ms`) | Pre-validated card records, CPU-remapped locators, parallel `round`, **quad PSO warming (`216 -> 0` misses)** |
| **Stage 7** | **Kept** | `083012` | 2m | `44.8` | **`30.8`** (`32.4`) | `7,108` | **`45.6`** (`21.94 ms`) | Direct hardware `V#` in `HostHeap` (`200 MiB`), `RECORDS_SELF`, zero-software-bounds buffers (`SALU -53%..-94%`) |
| **Stage 8** | **Kept** | `102223` | 2m | `45.4` | **`31.4`** (`31.8`) | `6,981` | **`46.2`** (`21.64 ms`) | Exact FMA `format_load`, const `v_cmp_class`, 3-inst `nan_guard`/`med3`, zero-SALU `V#` + `no_default_heap_robustness` (`0` >50ms) |
| **Stage 9** | **Kept** | `112134` | 2m | `45.2` | `29.9` (`33.5`) | `7,297` | **`46.9`** (`21.31 ms`) | Branchless `lds_sink`, `v_mbcnt` collapse, RDNA `trig_turns`, `legacy_mul`/`fmad`, bitmask `emit_indices` |
| **Stage 10 (+ VRC #2)** | **Kept** | `114346` | 2m | **`46.3`** | **`31.5`** (`31.8`) | `6,992` | **`47.6`** (`21.00 ms`) | Scoped `COMMON` texture barriers, double `PFP_SYNC_ME` cut, off-critical-path `audit_and_reclaim` (`prep -0.57 ms`) |
| **Stage 11** | **Kept** | `121023` | 2m | **`46.5`** | `29.9` (`33.4`) | `6,697` | — (`8–10k: 42.6`) | Fixed `INDEX_ACCESS`/`COPY_ACCESS` masks, scoped `record_joint`, Present skip, SWAR `port_descriptors` (`3.7×`) |
| **Stage 12** | **Kept** | `125726` | 2m | **`47.0`** | **`32.2`** (`31.0`) | `6,570` | — | Deferred GFX11 EndCB RB flushes (`-51%`), async `victory-bury`, `stand_in` fast-reject — **first 2m double-target clear!** |
| **Stage 13** | **Kept** | `131931` | 2m | **`47.1`** | **`32.6`** (`30.7`) | `6,826` | `47.7` (`20.96 ms`) | Tightened pre-RB triggers (`-71.3%` EndCB drains), shared `watch::writing` (`-88%` wait), lock-free `jobs::Pool` |
| *Stage 13 (6m check)* | *Ref* | *`132734`* | *6m* | *`50.1`* | *`30.5`* (`32.7`) | *`6,383`* | *`48.3`* (`20.70 ms`) | *Full-lap baseline check: 1% low `1.5 FPS` (`1.45 ms`) shy of `32.0` target* |
| Stage 14 | Reverted | `150626` | 6m | `48.5` | `30.1` (`33.2`) | `6,794` | `48.3` (`20.69 ms`) | Narrowing `UNDEFINED`/`GENERAL` pre-RB flushes shifted rather than removed GPU work (`-0.01 ms`); exposed 240 ms 1M `records` GC |
| **Stage 15d (+ VRC #3)** | **Kept** | `170757` | 2m | **`47.7`** | **`32.7`** (`30.6`) | `6,766` | **`49.0`** (`20.40 ms`) | **NEW 2-MIN RECORD:** Direct hardware `T#` (`272 MiB`), safe RADV speculation/hoisting/LICM, 1M `records` GC fix |
| **Stage 15e (+ VRC #3)** | **Kept** | `171611` | 6m | **`50.1`** | **`31.6`** (`31.7`) | `6,472` | **`49.2`** (`20.32 ms`) | **6-min 1% low `+1.1 FPS`, per-draw slope `-14.7%` (`1.43 -> 1.22 ms/1k`), `worst-10% +2.0 FPS`; only `0.45 ms` shy of `32.0`!** |

---

## 2. What Worked (Highest-ROI Wins Across Stages 1–15)

### A. Eliminating Descriptor Indirection & Scalar/SMEM Latency in Shaders (Stages 4, 6, 7, 8, 9, 15)
Offline ACO ISA probing on real game shaders revealed that translated Xbox shaders were heavily **SALU + SMEM latency-bound** (e.g., `ps_e063`: `521 SALU / 93 SMEM`; `ms_9aff`: `3,498 SALU / 496 SMEM / 58 spilled SGPRs`).
- **Cumulative ISA collapse:** Across Stages 4 -> 6 -> 7 -> 8 -> 9 -> 15, `ps_e063` dropped from `521 SALU / 93 SMEM` to `< 70 SALU / ~25 SMEM`, `ms_9aff` went from **`58 spilled SGPRs -> 0 spilled SGPRs` (`-100%`)**, and Stage 15 alone cut aggregate SMEM loads `-16.6%`, SMEM clauses `-22.8%`, Latency `-9.4%`, and per-draw frame slope **`-14.7%`** (`1.43 -> 1.22 ms / 1k draws`).
- **Key architectural pattern that consistently won:** **Zero-branch, hardware-native descriptors in `HostHeap`** (`V#` at Stage 7, `T#` at Stage 15) + **compile-time bounds proofs** (`table_base_slot = umin(base >> 5, VSHARP_NULL)`, 4,096-slot null guard zones) so RADV's NIR/ACO can prove descriptor loads `ACCESS_CAN_SPECULATE`, hoist them to dominators and out of loops (`radv_licm_filter`), and clause them into single `s_clause` bursts without branches.
- **Targeted VALU & control-flow cleanups (Stages 8–9):** Exact double-float FMA `format_load` (`-86%` vertex unpack instructions), constant-mask `v_cmp_class`, 3-instruction RDNA `nan_guard`/`med3`, branchless `lds_sink` (`-45%` mesh branches), constant-mask `v_mbcnt` collapse (`VGPR 36 -> 24`), RDNA `trig_turns`, and `legacy_mul`/`legacy_fmad` each paid off cleanly without occupancy regressions.

### B. GPU Pipeline Barriers & Cross-CB GFX11 RB Flush Deferral (Stages 10, 11, 12, 13)
- **Scoped `D3D12_RESOURCE_STATE_COMMON` on textures + double `PFP_SYNC_ME` cut (Stage 10):** Replaced `ALL_COMMANDS + MEMORY_READ|WRITE` on non-staging textures with exact flag-derived stages/accesses and stopped double `EXECUTE_INDIRECT` `PFP_SYNC_ME` barriers around compute-clamped indirects (`unnamed` barriers `25.0 -> 2.2/f`, `-91%`).
- **Fixed Enhanced Barrier bitmask bugs & scoped `record_joint` (Stage 11):** Fixing `INDEX_ACCESS` (`0x2` `CONSTANT_BUFFER` -> `0x4` `INDEX_BUFFER`) and `COPY_ACCESS` plus scoping `record_joint` to actual pass work pushed `8–10k` draw throughput up `+2.1 FPS` and lifted GPU utilization (`+9.4 W` less barrier idling).
- **Cross-CB deferred GFX11 EndCB RB flushes in RADV (Stages 12–13):** Propagating `RADV_RB_DIRTY_{COLOR,DEPTH,INV_L2}` across consecutive primary graphics command buffers in `radv_amdgpu_cs_chain` eliminated **`71.3%` (`140,180 / 196,610`)** of EndCB `CACHE_FLUSH_AND_INV_TS_EVENT` drains, pushing 2-min past both targets (`47.1 avg / 32.6 1% low`).

### C. Eliminating Live Stutters & CPU Critical-Path Contention (Stages 6, 10, 11, 12, 13, 15)
- **Quad-mask PSO warming (Stage 6):** Discovering and warming `521` runtime `Pending::quad_of` variants eliminated **`210–216` live in-run shader compiles** (`0` pipeline misses from Stage 6 onward, instantly recovering `+1.9 FPS` 1% low and `-24 ms` max spike).
- **Off-critical-path maintenance & lock-free CPU paths:** Moving `records::audit_and_reclaim` off the submit critical path (Stage 10), 8-slot SWAR `port_descriptors` (`3.7×` faster, Stage 11), async `victory-bury` texture dropper (Stage 12), shared `watch::writing` guards (`-88%` lock wait, Stage 13), lock-free `jobs::Pool` (Stage 13), and fixing the `1,048,576`-slot stop-the-world `records` GC (Stage 15, eliminating the `240.66 ms` spike and locking `taken` at `524,293` with `~134k` free cushion).

---

## 3. What Did NOT Work — Lessons & Dead Ends (Never Repeat)

| Stage / Trial | What Was Tried | Why It Failed / Regressed | Permanent Rule / Lesson |
| :--- | :--- | :--- | :--- |
| **Stage 1** (`perf-cont-stage1-ctxroll-prelude-split.patch`) | Split `HostList::prelude` into multiple `ResourceBarrier` calls + extra RADV/vkd3d state dedup | Regressed `41.6 -> 39.3` avg / `29.0 -> 24.2` 1% low | Never split `HostList::prelude` barriers; RADV already deduplicates hot GFX11 context regs via `gfx11_opt_set_context_reg` |
| **Stage 2** (`perf-cont-stage2-joint-copy-barriers.patch`) | Routed buffer `COPY`/`CLEAR_UAV` to Enhanced Barriers (`COPY_DEST`) | Regressed `41.6 -> 39.1` avg (`gpu_wait +1.04 ms`) — `VK_ACCESS_2_TRANSFER_WRITE` triggers heavier RADV flushes | Keep barrier stage/access changes paired with RADV `src_access_flush` analysis (as done safely in Stage 10) |
| **Stage 3** (`perf-cont-stage3-branched-resolved-records.patch`) | Per-lookup `if/else` shortcuts in shaders + interleaved atomics/WC stores in `records::round` | Regressed `41.6 -> 38.3` avg: doubled SMEM clauses (`216 -> 446`) and added `+2.8 ms` to `prep` from WC buffer flushes | **Never** branch around individual descriptor loads; **never** interleave atomics/locks with WC ReBAR VRAM stores — always batch pure sequential AVX WC bursts |
| **Stage 5** (`perf-cont-stage5-mesh-dynamic-counts-cull-prim.patch`) | Dynamic `SetMeshOutputCounts` + `SV_CullPrimitive` on all mesh shaders | Regressed `43.9 -> 42.0` avg: RADV wraps dynamic exports in `s_waitcnt expcnt(0)` + extra `s_barrier`s; upstream compute culling already packs meshlets | Keep constant `SetMeshOutputCounts(128, 128)` so `exp pos0` + `exp prim` issue back-to-back without `expcnt(0)` |
| **Stage 8 trial** (`waits.rs` `SyncAfter` narrowing) | Cleared `after == 0` on non-shading barriers without clearing shader `dirty` tracking | Raised `full RAW` (`153.7 -> 157.5/f`) and dipped 1% low `31.4 -> 29.0` | Any barrier narrowing must preserve `dirty` tracking invariants |
| **Stage 12 trial** (`host.rs::legal_for` `0xC0 -> 0xE0`) | Normalized depth state `0xC0 -> 0xE0` | Broke `fidelityfx.rs:730` exact state equality check -> FSR 4 skipped upscaling (black screen behind HUD) | Never normalize depth states touched by FSR 4; always inspect `screenshot.png` immediately after every run |
| **Stage 14** (`perf-cont-stage14-radv-undef-and-tex-locks.patch`) + offline `mark_fast` | Narrowed RADV `UNDEFINED`/`GENERAL` pre-RB flushes (`-73%` triggers); tried DXIL `mark_fast` offline | `mark_fast` broke `legacy_mul` `fmulz` pattern (`+179` InvThr); RADV narrowing merely shifted the same RB flush 1 CB later (`-0.01 ms` net at 6.5k draws) | Pre-RB triggers are already near the floor; shifting a mandatory flush by 1 CB yields zero net GPU win |
| **Stage 15a–15c** (in-stage mirror prototypes) | Reverse index (`HashMap` / `CanonTsharpSlot` spinlock + `overflow: Vec<u32>`) for `T#` mirroring | `heaps_wait` spiked to `8.0–12.2 ms` (starving GPU, dropping sclk `2732 -> 2481 MHz`) because default white/black/blank textures are bound in thousands of view slots | **Never** put locks or mutable reverse lists on shared canonical slots; hot shared textures must have **zero atomic writes** in `process_runs` |
| **Stage 15 RADV speculation prototype (`radv3`)** | Speculating unclamped push-constant descriptor offsets in `radv_nir_lower_descriptors.c` | Unsafe for FSR 4 / vkd3d meta shaders (unclamped dynamic offsets can OOB-fault when speculated past a guard branch) | Only speculate descriptor loads with **proven constant-bounded indices** (`umin`/`iand`/`bcsel` `<= 0x20000000`), verified under `VKD3D_CONFIG=no_default_heap_robustness` |

---

## 4. Visual Regression Checks Summary (VRC #1–#3 — ALL PASS)

| Check | Stage | Runs Audited (`2560×1440`, `y=420..1360` non-HUD) | Magenta / Cyan / Black / White Outliers | Visual Verdict |
| :--- | :---: | :--- | :--- | :--- |
| **VRC #1** | Stage 5 | Baseline `034239`, Stage 4 `062013`, Stage 5 `070003` | `0.0000% / 0.0000% / 0.0000% / <=0.016%` | **PASS** — spotless geometry, reflections, shadows, foliage |
| **VRC #2** | Stage 10 | Baseline `034239`, Stage 8 `102223`, Stage 9 `112134`, Stage 10 `114346` | `0.0000% / 0.0000% / <=0.008% / <=0.018%` | **PASS** — clean cabin, marina, skyline, zero NaN/flicker |
| **VRC #3** | Stage 15 | Baseline `034239`, Stage 15d 2m `170757`, Stage 15e 6m `171611` | `0.0000% / 0.0000% / 0.000% / <=0.001%` | **PASS** — crisp `T#` textures/mips even at `10,390 draws/f` |

---

## 5. Data-Backed Stage 16+ Plan of Attack (Closing the Final `0.45 ms` Gap to `>= 32.0 FPS` 1% Low!)

Stage 15e's 6-min linear regression against Stage 13 6-min tells the entire story with mathematical precision:
- **Stage 13 6-min:** `frame_ms = 11.40 + 1.43 * (draws/1k)` (`p99 = 32.7 ms`, `1% low = 30.5 FPS`, `heaps_wait = 0.75 ms`, `prep = 2.84 ms`)
- **Stage 15e 6-min:** `frame_ms = 12.40 + 1.22 * (draws/1k)` (`p99 = 31.7 ms`, `1% low = 31.6 FPS`, `heaps_wait = 1.61 ms`, `prep = 3.68 ms`)

Stage 15 cut GPU per-draw cost by **`-0.21 ms / 1k draws`** (`-1.37 ms` at `6.5k` draws, `-1.68 ms` at `8.0k` draws, `-2.10 ms` at `10k` draws), **but** added **`+0.86 ms` mean (`+1.17 ms` p95, `+1.63 ms` max) to `heaps_wait`** (`0.75 -> 1.61 ms`, peaking `2.07–2.36 ms` on the slow frames and causing `4` low-`gpu_wait` CPU-starved windows like `16:18:22` `gpu_wait = 0.37 ms`!).

### Stage 16 (Zero Shader/Pipeline Rewarm — Pure `victory-gpu` CPU/Memory Optimization)
1. **Eliminate the `6.29 MiB` `propagate_dirty_tsharps` scan via Lock-Free Inline `hslot` Hints in `CanonTsharpSlot` (`crates/victory-gpu/src/records.rs`):**
   - **Root cause:** Right now, whenever even *one* streaming texture finishes uploading or flips a mip (`on_canon_descriptor_write`), `propagate_dirty_tsharps` scans all **`1,572,864` (`6.29 MiB`) `heap_copy` `cells`** synchronously on the `heaps_wait` critical path — **~10 times per frame (`~60 MiB/frame`!)**.
   - **Fix:** `CanonTsharpSlot` is already `#[repr(C, align(64))]` with `seq` (4 B) + `words[8]` (32 B) = `36 B` used and **`28 BYTES COMPLETELY UNUSED`** in the same cache line! Store `hint_len: AtomicU32` (`0..=6`, or `OVERFLOW = 7`) + `hints: [AtomicU32; 6]` (`28 B` exact -> still `64 B`!) inside `CanonTsharpSlot`:
     - In `process_runs` / `beside`: if `hint_len.load(Relaxed) >= OVERFLOW`, do **nothing** (0 atomic writes, 0 contention on hot shared white/black/blank textures!); else if `hslot` is already in `hints[0..len]`, do nothing; else lock-free append (or flip to `OVERFLOW` once the 7th distinct `hslot` binds it). Reset `hint_len = 0` when `Canon::reclaim` frees the slot.
     - In `propagate_dirty_tsharps`: for every dirty `cslot` with `hint_len < OVERFLOW` (99%+ of streaming texture mip updates!), directly check its `<= 6` `hints` and update any matching `cells[hslot] == cslot` in **`< 1 µs`** — **skipping the `6.29 MiB` `cells` scan completely** unless a dirty `cslot` actually overflowed!
   - **Also trim `process_runs` `T#` writes:** Only read/write `tbuf` when a slot is actually a non-buffer texture/typed-buffer (`new_slot != 0`) or transitioned *from* a live texture (`old_slot != 0`), eliminating unnecessary `null_desc` WC bursts for pure buffer/empty runs!
2. **Audit & Trim the Remaining `>50 ms` CPU Spikes (`16:19:49` `98.9 ms`, `16:18:52` `75.7 ms`, `16:20:03` `72.6 ms`, `16:19:27` `refresh 6.55 ms`, `thin_ms +1.74 ms`):**
   - Inspect why `thin_ms` rose `35.75 -> 37.49 ms` (`+1.74 ms`, `beside` / `beside_uav` `T#` mirroring on buffer-only tables) and check if any of the `6` `>= 60 ms` seconds in Stage 15e share an easily fixable CPU bottleneck (`refresh`, `dstorage` `libdeflater`, or `beside` `T#` mirror skips).
- **Expected Stage 16 Result `[inference]`:**
  - `heaps_wait` drops **`1.61 -> ~0.70–0.85 ms`** (`-0.8 ms` mean, `-1.2 ms` p95!), `preparing_ms` drops **`3.68 -> ~2.85 ms`**, `thin_ms` drops **`37.5 -> ~35.7 ms`**.
  - **6-min `nort`:** **`51.5–52.5 FPS` avg** (well above `46.6`), **`32.6–33.6 FPS` 1% low** (`p99 ~29.8–30.7 ms`, cleanly clearing `>= 32.0 FPS` by `+0.6` to `+1.6 FPS`!).
  - **2-min `nort`:** **`48.5–49.5 FPS` avg**, **`33.5–34.5 FPS` 1% low**!

### Stage 17+ Contingency (Only If Needed) & Final Sign-Off Gate
- If 6-min 1% low still needs extra headroom after Stage 16, next highest-ROI zero-rewarm levers are: (a) enabling `libdeflater` by default for DirectStorage zlib (`dstorage.rs`, reducing 7800X3D core contention during heavy streaming spikes like `16:19:49` / `16:18:52`), (b) AVX2 BCn 64 KiB texture detiling (`victory-formats/src/texture.rs`), and (c) inspecting `refresh` `3–6.5 ms` spikes (`watch.rs` / `host.rs`).
- **Final Sign-Off Gate (on clean committed `HEAD` with matching `victory.exe` / `victory.source`, no `RUN_STALE=1`):**
  1. Clean **2-min `nort`** AND **6-min `nort`** BuildWatch 1440p `downtown` BOTH `>= 46.6 FPS` avg AND `>= 32.0 FPS` 1% low (`0` errors / `0` GPUVM faults / `0` pipeline misses).
  2. Clean **6-min `rt`** BuildWatch 1440p `downtown` sanity check (`0` errors / `0` faults, spotless visuals).
  3. **Final VRC** (direct inspection + `PIL.Image` pixel audit on `2m nort`, `6m nort`, `6m rt` vs Baseline `034239`).
  4. Full offline test suites (`victory-shader`, `victory-gpu` exact 6 known, `victory-hle` exact 5 known, RX 7900 XT `um` card test).
  5. Updated `docs/ARCHITECTURE-PERF.md` + `.claude/session-summary.md`, clean git tree on `feat/performance-optimizations-continued` (never merge/push `main`).
