# Goal — reduce resident RAM without changing the rendered UI

Baseline `e765253`, 2026-12-12. Proposed in a branch for review. The final request for a PR governs publication. The working priorities below were reconstructed from [the previous measurements](../../perf/README.md#memory-footprint-second-pass-2026-10-17). No separate numbered P1 plan was present in the checkout.

## Working plan and experiment log

1. **P1, demo source.** Verify how much of the process-count slope comes from the sixty stored readings. Generate one step on the gatherer and wrap after 59. Keep the existing fixture loader, timing, reduced activity and bounded delivery. The 62-step parity test crosses the wrap. At 1,000 processes a 102 s run at 500 ms applied 205 readings in each build. Medians of anonymous KiB in successive 30 s windows starting at 10 s were 95,368 / 95,372 / 95,372 before and 30,844 / 30,844 / 30,844 after P1. CPU was 4.03% / 4.04% of one core. This removed a retained working set. There was no sustained growth here.
2. **P2, GPU columns.** Replace the map of five strings per node with slots indexed by tree position. Initialize a slot only when painting a GPU column. Rebuilding the tree discards the slots. Test missing values, idle, reuse and a new snapshot. In paired 13 s runs at 5,000 synthetic processes, P1 → P2 was 53,976 → 50,076 anonymous KiB. At 1,000 in reverse order it was 31,896 → 30,912.
3. **P3, Details.** Keep numeric sorting and key navigation independent of formatting. A row is formatted on its first visit and stays with its entry through sorting. Refresh discards it. A single recorded synthetic step with 5,000 processes on Processes isolated the UI path from the generator. Baseline → P2 → P3 was 59,304 → 52,104 → 46,660 anonymous KiB, one 12 s run each. With Details open, two 17 s repeats per side at 500 ms measured 56,304 / 57,144 before and 50,818 / 48,260 after. UI pass p95 was 0.348 / 0.334 ms before and 0.365 / 0.363 ms after. First-paint cost matters. No claim that all frames became faster.
4. **P4, hidden graphs.** Invalidate both local and positioned geometry immediately. Test paint, new sample while hidden and repaint. A temporary Rust allocation counter on 64 graphs of 60 points (102 × 60 logical pixels each) found 1,687,265 live requested bytes after paint in both versions. After new samples without repaint the median fell from 1,687,265 to 570,081 bytes over the last 22 of 25 passes. This benefit requires previously drawn graphs that are now hidden.
5. **P5, daemon icons.** Avoid deep copies at publication and during selection for IPC. The published map and collector now share immutable icons. Only requested payloads are cloned into the wire response. The replacement test holds a previous snapshot across a map change. A temporary launcher created 32 distinct unprivileged processes and desktop files with valid 128 KiB SVGs. Both builds returned all 4,194,304 bytes exactly. In one private session, 23 s per run, daemon anonymous KiB were 23,824 (original pair), 7,940 (old UI, new daemon), 7,680 (new pair), 20,788 (original pair). Post-warmup minor faults were 6,709 / 504 / 400 / 6,809. This is a deliberately icon-heavy workload. Allocator retention contributes to the measured difference.

6. **P6, exiting applications.** Sharing still left one retained payload per historical ID. Keep the current and previous daemon app inventories so the previous list can still request icons during an asynchronous refresh. Three waves of 16 distinct processes each ran for 9 s, with 6 s gaps and a 128 KiB SVG per ID. The daemon medians in seconds 57–64, after the last group exited, were 22,116 KiB on baseline, 9,764 after P5, and 4,026 after P6. The corresponding starting windows (seconds 3–6) measured 3,208 / 3,188 / 3,216 KiB. One 65 s run per version. The UI was still around 34 MiB at the end in all three. Final daemon check with 32 simultaneously active IDs returned all 4 MiB byte for byte and used 7,672 anonymous KiB. A separate 30 s regular Processes smoke applied 34 readings with UI / daemon at 28,504 / 3,344 KiB.

## Measurements and interpretation

Debian 13 x86-64, Linux 6.12.113, six logical CPUs, Rust 1.96.1, locked release builds with default features. GUI runs used a private HOME, XDG directories, session bus and Xvfb 1280 × 800, Mesa software rendering with two worker threads. No system installations. The private session has no user systemd instance. Measurements apply to this setup. No equivalence to hardware Vulkan, AMD or KDE Wayland is assumed.

A temporary Python sampler read each PID's `smaps_rollup`, `stat`, `status`, maps and file descriptor counts every ~250 ms. The primary metric is `Anonymous` in KiB, converted below using 1,024 KiB per MiB. For each run take the median from second 3 to 0.3 s before the deadline, then the median of those medians. CPU is the user plus system tick delta over that interval. Check frames and applied readings via `--stats-file`. Library sharing and other concurrent builds changed file PSS, so do not ascribe the full RSS or PSS delta to heap memory. No elevated perf access was available. Only the longer diagnostic traces used an additional sampling thread with glibc `mallinfo2`.

- Live Processes, glow, original / P5 / P5 / original, 35 s each, 39 readings each. UI 30,928 / 27,816 / 26,052 / 26,692 KiB. The medians moved from 28.13 to 26.30 MiB, but the ranges overlap. The daemon stayed near 3.38 MiB. UI CPU was 2.61 / 2.58 / 2.57 / 2.67%. A 28 s default-page pair measured 29,468 → 26,932 KiB in the UI. More native repeats are needed to establish an ordinary desktop percentage.
- Processes, glow, `--synthetic 1000`, 16 s each, same alternating order, 17 readings each. UI 95,264 / 32,944 / 31,460 / 92,916 KiB or 91.88 → 31.45 MiB (−65.8%). UI CPU was 2.15 / 2.01 / 1.85 / 2.15%. With 5,000 processes the 16 s pair measured 327,440 → 44,290 KiB (−86.5%). UI pass p95 went from 1.327 to 1.680 ms in that pair.
- Processes, wgpu, `--synthetic 1000`, 18 s, 19 readings each. UI 93,532 → 27,852 KiB. UI pass p95 1.133 → 1.160 ms.
- The display-free cloud benchmark wrapped Rust's system allocator and replayed the same steps through the two trees, Details and Services. The first update with 1,000 synthetic processes retained 1,723,713 → 816,045 requested bytes in those models before drawing. The median number of allocations plus reallocations per update was 63,246 → 32,117 (three runs, steps 5 through 60). At 5,000 processes the first update retained 9,654,154 → 5,413,977 bytes. These counts exclude the renderer.

- In the final UI, 132 s at 500 ms with 1,000 synthetic processes produced 265 readings. From second 10, four consecutive 30 s medians of anonymous KiB were 36,296 / 36,480 / 36,480 / 36,480. File descriptors stayed at 11 and mappings at 339, with zero swap. The glibc in-use plus mmap estimate rose from 37,358 to 37,364 KiB across the same windows. This short run cannot exclude smaller or workload-specific leaks.

## Controls, rejected shortcuts and open work

- A single 1,000-process fixture pair went in the other direction, 30,632 → 31,624 anonymous KiB. Do not extrapolate a deterministic whole-process saving from small fixtures. A short Details run also reported a 7.990 ms p95. The original had a 7.129 ms outlier. Longer repeats are reported above.
- The ordinary workspace tests, diagnostic client tests, backend platform/Linux/types release tests, formatting and Rust 1.96.1 all-target workspace Clippy passed. An initial debug-only failure in the new graph test was fixed by explicitly clearing the unused texture delta. Release offscreen tests passed. 62 of 67 PNGs were byte-identical on the first comparison. Five Batteries/Cooling captures differed with moving fans. In a separate pair of test builds with only the harness setting fan animation off, all seven affected-suite renders matched pixel for pixel. The production animation and its motion tests remain enabled.
- During a paused snapshot the row caches can grow to the number of visited rows. The UI still caches unique app IDs across exits. A temporary 384-ID injection with 64 KiB payloads held 25,198,224 extra requested bytes in the UI icon cache. Replaying the first 128 IDs did not grow it. A proposed UI eviction protocol was left out because a returning app could show a fallback icon during redecoding. Next, test an inactive-cache budget with pinned visible icons, delayed worker results, pauses and re-entry on a native desktop. Keep the IPC format and displayed icons intact.
- Use the existing isolated idle harness for a hardware run with the actual desktop driver. Keep the same process population and vary tab switching and scrolling under pause. Record the per-process anonymous footprint and p95 before deciding whether to narrow the cache further. Do not use the historical GPU numbers as controls.

## Original request (copy)

> Изучи этот репо https://github.com/0FL01/win10-task-manager-on-linux
>
> Изучи последние коммиты, нужен план по оптимизации потребление RAM без визуального регресса
> Во время планирования ТЕБЕ нужно проводить профилирование, писать бенчмарки, что бы на уровне ядра, оценить утечки, именно на низком уровне, всё проверить, код как пример используется это только треть дела, основной профит будет что ты во время планирование пишешь временные скрипты для оценки утечек текущей реализации, и так несколько бенчмарков делаешь, с углублением и рефлексирование, а после уже пишешь план действий где можно выжать ещё больше перфоманса
>
> Приступай к профилированию
>
> итеративно прощупать и после предложить план, уточняю, план это езда по GPS, а не по рельсам, план мнём как глину (глиномес)
>
> Переходи от RECON к реализации цели, план работ это GPS навигатор, а не рельсы
>
> Используй текущий план как карту гипотез, а не жёсткий маршрут, начинай с P1
>
> Работай автономно длинными циклами: профилирование -> гипотеза -> временный прототип/бенчмарк -> измерение -> анализ -> следующий эксперимент (если профит детерминирование получен - коммит и пуш в main, далее это будет как baseline для последующих правок (т.е закрепляем результат и идём дальше)
>
> При неудачах выясняй почему ожидания не подтвердились, пересматривай гипотезы и пробуй другие подходы, не Зацикливайся на одном направлении и свободно меняй приоритеты по результатам экспериментов
>
> Успешные оптимизации интегрируй в main (прод бинарник), проверяй end to end прирост
>
> После существенных изменений, перепрофилируй бинарник, утечка может переместиться
>
> Продолжай исследование и реализацию, пока останется перспективное проверяемые гипотезы, в финале покажи измеренные результаты, неудачные подходы и оставшиеся ограничения, и сборка бинарника
>
> ---
>
> Делай копию плана и моей подсказки в цель, помни что документ с целью это глина, её можно мять как угодно по ходу работ, в эту глину пиши удачи/неудачи
>
> Используй саб агентов для работы
>
> прототипируй на своём облачном сервере и после открывай PR если достиг заметных результатов
