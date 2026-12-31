//! Tipos compartidos entre el servidor, el agente y la CLI.

mod model;
mod node;
mod pace;
mod proxy;
mod remote;
mod validate;

pub use model::*;
pub use node::{
    BackupChain, ConsoleStream, FolderError, ImageError, NoKvm, NodeApi, REPLICA_PREFIX,
    ReplicaDisk, ReplicaManifest, S3Store, S3Target, SECURE_VARS, ShutdownTimeout, StaleRam,
    TPM_STATE, VM_STATE_FILES, backup_disk_file, backup_state_file, is_vm_file,
};
pub use pace::{Limit, Pace};
pub use proxy::{Proxy, proxy, proxy_for, set_proxy};
pub use remote::{
    CALL_PATH, CONSOLE_PATH, CONSOLE_UPGRADE, Call, ConsoleQuery, IMAGE_PATH, IMPORT_PATH,
    ISO_PATH, ImageQuery, RemoteError, TASK_PATH, Task, TaskLine, UploadQuery, VM_FILE_PATH,
    VM_FILE_SIZE, VmFileQuery,
};
pub use validate::{
    FieldError, MAX_FW_ADDRESSES, MAX_FW_RULES, cidrs_overlap, download_url, firewall_errors,
    is_export, is_folder_name, is_folder_path, is_hostname, is_image_name, is_iso_name,
    is_public_ip, is_server, is_shared_store, is_snapshot_name, is_ssh_key, is_thin_pool,
    is_usb_ref, list_name, normalize_mac, parse_cidr4, parse_ports, validate, validate_cloud_init,
    validate_cpu_limit, validate_disk_options, validate_dns, validate_download_url, validate_rate,
    validate_s3, validate_static_ip, validate_update,
};

use serde::{Deserialize, Serialize};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Así empieza la línea del registro con la contraseña inicial de `admin`: la web no la enseña.
pub const ADMIN_PASSWORD_LOG: &str = "usuario admin creado con contraseña aleatoria";

/// Respuesta de `GET /api/health`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Health {
    pub status: String,
    pub version: String,
}
