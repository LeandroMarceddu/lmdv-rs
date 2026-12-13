# Rune patches

There are no local patches. The former toolbar/tab-strip patches were retired
upstream through anomalyco/rune#6729 (flexible Toolbar centre and label) and
#6781 (Saved status, ShrinkThenScroll intrinsic widths and drag threshold).

`scripts/apply-rune-patches.sh` is a safe no-op; `scripts/check-vendor.sh`
verifies the pin and rejects any new `.patch` file here.
