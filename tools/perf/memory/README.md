# Where the memory of a process goes

`inspect.cs` sorts a process's memory by what each region is: heap, stacks, code, mapped files and
the memory the graphics driver maps into it. Without `own` it asks Windows for page attributes only,
so it can look at a program that is in use.

```powershell
Add-Type -TypeDefinition (Get-Content tools/perf/memory/inspect.cs -Raw)
$report = [MemoryMap]::Read($id, $false)
[MemoryMap]::Kinds($report)        # MiB by kind of region
[MemoryMap]::Modules($report, 10)  # the DLLs with the most private memory
[MemoryMap]::Biggest($report, 10)  # the largest other regions
```

Compare private commit as well as private working set. Windows can move most of a quiet program's
pages out of the working set, and the figure in Task Manager then falls without anything being freed.
Record the display scale too: pictures and windows take more memory at 200% than at 100%.
