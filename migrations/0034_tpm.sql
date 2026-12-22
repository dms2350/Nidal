-- TPM 2.0 virtual (docs/fase24-plan.md). Su estado vive en la carpeta de la VM, no aquí.
ALTER TABLE instances ADD COLUMN tpm INTEGER NOT NULL DEFAULT 0;
