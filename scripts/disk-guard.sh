# Sourced by check.sh and milestones-check.sh. Keeps agent build caches from filling the disk.
# Each worktree has its own target/ (several agents x ~30 GB filled C: on 2026-11-27), so this
# measures free space, not folder size, and only ever cleans this worktree's own target/.
free_gb() { df -P --block-size=1G "$1" 2>/dev/null | awk 'NR==2 {print $4}'; }
disk_free_gb() { free_gb .; }

# WSL: Linux lives in a growable file on C:. Warn only, since space freed inside Linux is reused first.
if [ -d /mnt/c ] && [ "$(free_gb /mnt/c)" -lt 15 ]; then
    echo "== disk-guard WARNING: C: has only $(free_gb /mnt/c) GB free. Compact the WSL disk (ext4.vhdx) from Windows. =="
fi
if [ -d target/debug ] && [ "$(du -s --block-size=1G target/debug | cut -f1)" -gt 30 ]; then rm -rf target/debug; fi
if [ "$(disk_free_gb)" -lt 25 ] && [ -d target/debug ]; then
    echo "== disk-guard: under 25 GB free, clearing target/debug/incremental =="
    rm -rf target/debug/incremental
fi
if [ "$(disk_free_gb)" -lt 25 ] && [ -d target/debug ]; then
    echo "== disk-guard: still under 25 GB free, clearing target/debug =="
    rm -rf target/debug
fi
if [ "$(disk_free_gb)" -lt 10 ]; then
    echo "disk-guard: only $(disk_free_gb) GB free. Builds need ~30 GB."
    echo "Build caches in sibling worktrees (safe to delete, they rebuild):"
    du -sh ../*/target 2>/dev/null
    echo "Fix: rm -rf <worktree>/target for idle worktrees, or remove merged worktrees with 'git worktree remove <path>'."
    exit 1
fi
