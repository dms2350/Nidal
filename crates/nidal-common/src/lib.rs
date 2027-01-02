//! Tipos compartidos entre el servidor, el agente y la CLI.

mod messages;
mod model;
mod node;
mod pace;
mod proxy;
mod remote;
mod validate;

pub use messages::english;
pub use model::*;
pub use node::{
    BackupChain, ChangesUnpublished, ConsoleStream, ContainerError, FolderError, ImageError, NoKvm,
    NodeApi, REPLICA_PREFIX, ReplicaDisk, ReplicaManifest, S3Store, S3Target, SECURE_VARS,
    ShutdownTimeout, StaleRam, TPM_STATE, VM_STATE_FILES, backup_disk_file, backup_state_file,
    is_vm_file,
};
pub use pace::{Limit, Pace};
pub use proxy::{Proxy, proxy, proxy_for, set_proxy};
pub use remote::{
    CALL_PATH, CONSOLE_PATH, CONSOLE_UPGRADE, Call, ConsoleQuery, IMAGE_PATH, IMPORT_PATH,
    ISO_PATH, ImageQuery, RemoteError, TASK_PATH, Task, TaskLine, UploadQuery, VM_FILE_PATH,
    VM_FILE_SIZE, VmFileQuery,
};
pub use validate::{
    CONTAINER_MIN_MB, FieldError, MAX_FW_ADDRESSES, MAX_FW_RULES, VM_MIN_MB, cidrs_overlap,
    download_url, firewall_errors, is_container_image, is_domain, is_export, is_folder_name,
    is_folder_path, is_hostname, is_image_name, is_iso_name, is_mount_path, is_public_ip,
    is_server, is_shared_store, is_snapshot_name, is_ssh_key, is_thin_pool, is_usb_ref, list_name,
    net_contains, normalize_mac, parse_cidr4, parse_mac, parse_net, parse_ports, validate,
    validate_cloud_init, validate_container, validate_container_mount, validate_cpu_limit,
    validate_disk_options, validate_dns, validate_download_url, validate_rate, validate_s3,
    validate_static_ip, validate_update,
};

use serde::{Deserialize, Serialize};

/// MiB de RAM como los enseña la web: 1536 → `1,5 GB`, con dos decimales como mucho.
pub fn gb(mib: u64) -> String {
    let n = format!("{:.2}", mib as f64 / 1024.0);
    let n = n.trim_end_matches('0').trim_end_matches('.');
    format!("{} GB", n.replace('.', ","))
}

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(test)]
#[test]
fn memory_is_shown_in_gb() {
    for (mib, text) in [
        (512, "0,5 GB"),
        (1024, "1 GB"),
        (700, "0,68 GB"),
        (10_240, "10 GB"),
    ] {
        assert_eq!(gb(mib), text);
    }
}

/// Así empieza la línea del registro con la contraseña inicial de `admin`: la web no la enseña.
pub const ADMIN_PASSWORD_LOG: &str = "usuario admin creado con contraseña aleatoria";

/// Respuesta de `GET /api/health`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Health {
    pub status: String,
    pub version: String,
}
