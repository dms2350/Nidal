//! Privilegios y roles, predefinidos (aquí) o propios (tabla `roles`). A cada usuario se le asignan
//! para todo el nodo o para una VM concreta, y sus privilegios son la unión de lo asignado.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// Privilegio fino. Los de sistema, usuarios y almacenamiento solo cuentan si se asignan para todo
/// el nodo; los de VM, también por VM.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, ToSchema)]
pub enum Priv {
    /// Ver el nodo, sus métricas, tareas y redes.
    #[serde(rename = "Sys.Audit")]
    SysAudit,
    /// Cambiar el nodo: actualizar Nidal y programar copias.
    #[serde(rename = "Sys.Modify")]
    SysModify,
    /// Gestionar usuarios y sus permisos.
    #[serde(rename = "User.Modify")]
    UserModify,
    /// Ver la VM.
    #[serde(rename = "VM.Audit")]
    VmAudit,
    /// Abrir sus consolas.
    #[serde(rename = "VM.Console")]
    VmConsole,
    /// Encender, apagar, pausar y reanudar.
    #[serde(rename = "VM.PowerMgmt")]
    VmPowerMgmt,
    /// Cambiar recursos, discos, tarjetas, CD-ROM, cortafuegos, notas y etiquetas.
    #[serde(rename = "VM.Config")]
    VmConfig,
    /// Crear y borrar VMs.
    #[serde(rename = "VM.Allocate")]
    VmAllocate,
    /// Hacer, volver a y borrar instantáneas.
    #[serde(rename = "VM.Snapshot")]
    VmSnapshot,
    /// Hacer copias de seguridad y restaurarlas.
    #[serde(rename = "VM.Backup")]
    VmBackup,
    /// Ver imágenes, ISOs y copias.
    #[serde(rename = "Datastore.Audit")]
    DatastoreAudit,
    /// Subir, descargar, importar y borrar imágenes, ISOs y copias.
    #[serde(rename = "Datastore.Allocate")]
    DatastoreAllocate,
}

use Priv::*;

impl Priv {
    pub const ALL: [Priv; 12] = [
        SysAudit,
        SysModify,
        UserModify,
        VmAudit,
        VmConsole,
        VmPowerMgmt,
        VmConfig,
        VmAllocate,
        VmSnapshot,
        VmBackup,
        DatastoreAudit,
        DatastoreAllocate,
    ];

    /// Se puede conceder para una sola VM.
    pub fn per_vm(self) -> bool {
        matches!(
            self,
            VmAudit | VmConsole | VmPowerMgmt | VmConfig | VmAllocate | VmSnapshot | VmBackup
        )
    }
}

/// Rol predefinido.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Role {
    /// Todo.
    Administrator,
    /// Todo sobre las VMs, y ver imágenes e ISOs para crearlas.
    #[serde(rename = "VMAdmin")]
    VmAdmin,
    /// Usar las VMs: verlas, consola, encender y apagar, copias.
    #[serde(rename = "VMUser")]
    VmUser,
    /// Ver todo sin cambiar nada.
    Auditor,
    /// Gestionar imágenes, ISOs y copias.
    DatastoreAdmin,
}

impl Role {
    pub const ALL: [Role; 5] = [
        Role::Administrator,
        Role::VmAdmin,
        Role::VmUser,
        Role::Auditor,
        Role::DatastoreAdmin,
    ];

    pub fn by_name(name: &str) -> Option<Role> {
        serde_json::from_value(name.into()).ok()
    }

    pub fn privs(self) -> &'static [Priv] {
        match self {
            Role::Administrator => &Priv::ALL,
            Role::VmAdmin => &[
                VmAudit,
                VmConsole,
                VmPowerMgmt,
                VmConfig,
                VmAllocate,
                VmSnapshot,
                VmBackup,
                DatastoreAudit,
            ],
            Role::VmUser => &[VmAudit, VmConsole, VmPowerMgmt, VmBackup],
            Role::Auditor => &[SysAudit, VmAudit, DatastoreAudit],
            Role::DatastoreAdmin => &[DatastoreAudit, DatastoreAllocate],
        }
    }
}

/// Privilegios guardados de un rol propio (lista JSON). Los que esta versión no conoce se ignoran.
pub fn parse_privs(json: &str) -> Vec<Priv> {
    serde_json::from_str::<Vec<serde_json::Value>>(json)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|v| serde_json::from_value(v).ok())
        .collect()
}

/// Los privilegios de un rol asignado: para todo el nodo (`vm` = `None`) o para una VM.
#[derive(Debug, Clone)]
pub struct Grant {
    pub vm: Option<String>,
    pub privs: Vec<Priv>,
}

/// ¿Dan estas asignaciones el privilegio, para todo el nodo (`vm` = `None`) o para esa VM?
/// Lo asignado para todo el nodo vale para cada VM; lo de una VM, solo para ella.
pub fn allows(grants: &[Grant], p: Priv, vm: Option<&str>) -> bool {
    grants.iter().any(|g| {
        let applies = match (&g.vm, vm) {
            (None, _) => true,
            (Some(gv), Some(v)) => p.per_vm() && gv == v,
            (Some(_), None) => false,
        };
        applies && g.privs.contains(&p)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn g(vm: Option<&str>, role: Role) -> Grant {
        Grant {
            vm: vm.map(str::to_owned),
            privs: role.privs().to_vec(),
        }
    }

    #[test]
    fn names_are_stable() {
        assert_eq!(
            serde_json::to_string(&VmPowerMgmt).unwrap(),
            "\"VM.PowerMgmt\""
        );
        assert_eq!(
            serde_json::to_string(&DatastoreAllocate).unwrap(),
            "\"Datastore.Allocate\""
        );
        assert_eq!(serde_json::to_string(&Role::VmUser).unwrap(), "\"VMUser\"");
    }

    #[test]
    fn global_grants_cover_every_vm_and_vm_grants_only_theirs() {
        let admin = [g(None, Role::Administrator)];
        assert!(allows(&admin, UserModify, None));
        assert!(allows(&admin, VmConfig, Some("a")));

        let user = [g(Some("a"), Role::VmUser)];
        assert!(allows(&user, VmPowerMgmt, Some("a")));
        assert!(!allows(&user, VmPowerMgmt, Some("b")));
        assert!(!allows(&user, VmConfig, Some("a")));
        assert!(!allows(&user, VmPowerMgmt, None));
        assert!(!allows(&[], VmAudit, Some("a")));
    }

    #[test]
    fn node_privileges_do_not_come_from_a_vm_grant() {
        let vm_admin_of_a = [g(Some("a"), Role::Administrator)];
        assert!(allows(&vm_admin_of_a, VmAllocate, Some("a")));
        assert!(!allows(&vm_admin_of_a, UserModify, Some("a")));
        assert!(!allows(&vm_admin_of_a, DatastoreAllocate, None));
    }
}
