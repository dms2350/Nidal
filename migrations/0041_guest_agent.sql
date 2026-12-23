-- Instalar qemu-guest-agent con cloud-init (docs/fase40-plan.md). Las VMs anteriores, sin cambios.
ALTER TABLE instances ADD COLUMN guest_agent INTEGER NOT NULL DEFAULT 0;
