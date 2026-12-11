# Radeon neural rendering runtime

LARP uses the public queue API from [RedDukeDev's DLSS 5 NR runtime](https://github.com/RedDukeDev/dlss5-nr-amd-custom/tree/ef16b95e35f5b3e0209cd942155663768a7d3c99), release 1.4.1, commit `ef16b95e35f5b3e0209cd942155663768a7d3c99`. The upstream MIT license is included in `LICENSE.RedDukeDev`.

The local patch promotes a newly prepared network before comparing its dimensions with the requested size. Previously, when a network became ready, the resize debounce could immediately request its predecessor again. This prevented evaluations from completing after resolution or F10 scale changes. The patch also splits one HLSL raw string into adjacent C++ literals to satisfy MSVC's length limit. Their concatenation preserves the upstream shader text.

The runtime writes `NR inference completed` with the frame number and dimensions on the first successful evaluation of each new network allocation. On the GPU-wait path the worker records it after the completion fence reaches the job's value. On the CPU-wait path it records it after successful synchronous evaluation. The SDK's asynchronous results counter advances at submission.

## Rebuild on Windows

Run the following PowerShell commands from this LARP checkout with Git, CMake, Python 3, Visual Studio 2022 C++ Build Tools, and a Windows SDK installed.

```powershell
$source = 'target/redduke-1.4.1-src'
$build = 'target/dlss5nr-runtime-1.4.1'
$patch = (Resolve-Path tools/dlss5nr/linear-network-resize.patch).Path
git clone https://github.com/RedDukeDev/dlss5-nr-amd-custom.git $source
git -C $source checkout --detach ef16b95e35f5b3e0209cd942155663768a7d3c99
git -C $source apply $patch
cmake -S "$source/runtime" -B $build -G 'Visual Studio 17 2022' -A x64
cmake --build $build --config Release --target dlss5nr_runtime --parallel 1
```

Package `target/dlss5nr-runtime-1.4.1/bin/Release/dlss5nr_runtime.dll` as `bin/dlss5nr/dlss5nr_runtime.dll` alongside the upstream 1.4.1 assets. Include the upstream MIT license with the binary.
