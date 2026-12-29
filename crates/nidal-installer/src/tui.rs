//! TUI del instalador (ratatui). `App` es una máquina de estados pura: `on_key` y `draw` no
//! tocan el sistema, así que se prueban sin terminal.

use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use ratatui::Frame;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders, Gauge, Paragraph, Wrap};

use crate::answers::{
    After, Answers, KEYBOARDS, Mode, NetworkAnswers, Sensitive, validate_cidr, validate_dns,
    validate_gateway, validate_hostname, validate_iface, validate_keyboard, validate_password,
    validate_ssh_key, validate_timezone, zones,
};
use crate::sysinfo::{Disk, Iface};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Keyboard,
    Disk,
    Network,
    Host,
    Password,
    Summary,
    Confirm,
    Progress,
    Done,
}

const FLOW: [Screen; 7] = [
    Screen::Keyboard,
    Screen::Disk,
    Screen::Network,
    Screen::Host,
    Screen::Password,
    Screen::Summary,
    Screen::Confirm,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Keyboard,
    Disk,
    Iface,
    Mode,
    Address,
    Gateway,
    Dns,
    Hostname,
    Zone,
    Pw1,
    Pw2,
    Ssh,
    SshPassword,
    Confirm,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Effect {
    None,
    ApplyKeyboard(String),
    StartInstall,
    Finish,
}

/// Valores de la red del live para rellenar la configuración estática.
#[derive(Debug, Default, Clone)]
pub struct Hints {
    pub gateway: Option<String>,
    pub dns: Vec<String>,
}

pub struct App {
    pub screen: Screen,
    pub disks: Vec<Disk>,
    pub ifaces: Vec<Iface>,
    hints: Hints,
    keyboard: usize,
    disk: usize,
    iface: usize,
    mode: Mode,
    address: String,
    gateway: String,
    dns: String,
    hostname: String,
    zone: String,
    pw1: String,
    pw2: String,
    ssh: String,
    ssh_password: bool,
    confirm: String,
    focus: usize,
    errors: Vec<(Field, String)>,
    progress: (usize, usize, String),
    result: Option<Result<(), String>>,
    notice: Option<String>,
}

impl App {
    pub fn new(disks: Vec<Disk>, ifaces: Vec<Iface>, hints: Hints) -> Self {
        let iface = ifaces.iter().position(|i| i.carrier).unwrap_or(0);
        let mut a = Self {
            screen: Screen::Keyboard,
            disks,
            ifaces,
            hints,
            keyboard: KEYBOARDS.iter().position(|k| *k == "es").unwrap_or(0),
            disk: 0,
            iface,
            mode: Mode::Dhcp,
            address: String::new(),
            gateway: String::new(),
            dns: String::new(),
            hostname: "nidal".into(),
            zone: "Europe/Madrid".into(),
            pw1: String::new(),
            pw2: String::new(),
            ssh: String::new(),
            ssh_password: false,
            confirm: String::new(),
            focus: 0,
            errors: vec![],
            progress: (0, 1, String::new()),
            result: None,
            notice: None,
        };
        a.prefill();
        a
    }

    /// Mensaje en rojo en la primera pantalla (p. ej. por qué falló el modo desatendido).
    pub fn with_notice(mut self, n: String) -> Self {
        self.notice = Some(n);
        self
    }

    fn prefill(&mut self) {
        self.address = self
            .ifaces
            .get(self.iface)
            .and_then(|i| i.ipv4.first().cloned())
            .unwrap_or_default();
        self.gateway = self.hints.gateway.clone().unwrap_or_default();
        self.dns = self.hints.dns.join(" ");
    }

    fn fields(&self) -> Vec<Field> {
        match self.screen {
            Screen::Keyboard => vec![Field::Keyboard],
            Screen::Disk => vec![Field::Disk],
            Screen::Network if self.mode == Mode::Static => {
                vec![
                    Field::Iface,
                    Field::Mode,
                    Field::Address,
                    Field::Gateway,
                    Field::Dns,
                ]
            }
            Screen::Network => vec![Field::Iface, Field::Mode],
            Screen::Host => vec![Field::Hostname, Field::Zone],
            Screen::Password => vec![Field::Pw1, Field::Pw2, Field::Ssh, Field::SshPassword],
            Screen::Confirm => vec![Field::Confirm],
            _ => vec![],
        }
    }

    fn focused(&self) -> Option<Field> {
        self.fields().get(self.focus).copied()
    }

    fn is_text(f: Field) -> bool {
        !matches!(
            f,
            Field::Keyboard | Field::Disk | Field::Iface | Field::Mode | Field::SshPassword
        )
    }

    fn text_mut(&mut self, f: Field) -> Option<&mut String> {
        Some(match f {
            Field::Address => &mut self.address,
            Field::Gateway => &mut self.gateway,
            Field::Dns => &mut self.dns,
            Field::Hostname => &mut self.hostname,
            Field::Zone => &mut self.zone,
            Field::Pw1 => &mut self.pw1,
            Field::Pw2 => &mut self.pw2,
            Field::Ssh => &mut self.ssh,
            Field::Confirm => &mut self.confirm,
            _ => return None,
        })
    }

    fn dns_list(&self) -> Vec<String> {
        self.dns
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect()
    }

    pub fn selected_disk(&self) -> Option<&Disk> {
        self.disks.get(self.disk)
    }

    /// Las respuestas que describe el formulario (con la interfaz ya resuelta).
    pub fn answers(&self) -> Answers {
        let iface = self
            .ifaces
            .get(self.iface)
            .map_or_else(|| "auto".to_string(), |i| i.name.clone());
        let stat = self.mode == Mode::Static;
        Answers {
            disk: self
                .selected_disk()
                .map(|d| PathBuf::from(&d.path))
                .unwrap_or_default(),
            wipe: true,
            hostname: self.hostname.clone(),
            timezone: self.zone.clone(),
            keyboard: KEYBOARDS[self.keyboard].to_string(),
            password: Sensitive::new(self.pw1.clone()),
            ssh_authorized_keys: if self.ssh.trim().is_empty() {
                vec![]
            } else {
                vec![self.ssh.trim().to_string()]
            },
            ssh_password: self.ssh_password,
            after: After::Reboot,
            network: NetworkAnswers {
                interface: iface,
                mode: self.mode,
                address: stat.then(|| self.address.clone()),
                gateway: stat.then(|| self.gateway.clone()),
                dns: if stat { self.dns_list() } else { vec![] },
            },
        }
    }

    /// Errores de los campos de la pantalla actual.
    fn validate(&self) -> Vec<(Field, String)> {
        let mut e = vec![];
        let mut chk = |f: Field, r: Result<(), String>| {
            if let Err(m) = r {
                e.push((f, m));
            }
        };
        match self.screen {
            Screen::Keyboard => chk(Field::Keyboard, validate_keyboard(KEYBOARDS[self.keyboard])),
            Screen::Disk if self.disks.is_empty() => chk(
                Field::Disk,
                Err("no hay discos candidatos (mínimo 16 GiB y nada montado)".into()),
            ),
            Screen::Network => {
                match self.ifaces.get(self.iface) {
                    None => chk(
                        Field::Iface,
                        Err("no se detectó ninguna interfaz de red".into()),
                    ),
                    Some(i) => chk(Field::Iface, validate_iface(&i.name)),
                }
                if self.mode == Mode::Static {
                    let cidr = validate_cidr(&self.address);
                    chk(Field::Address, cidr.clone().map(|_| ()));
                    match cidr {
                        Ok((ip, p)) => chk(Field::Gateway, validate_gateway(&self.gateway, ip, p)),
                        Err(_) => chk(
                            Field::Gateway,
                            self.gateway
                                .parse::<std::net::Ipv4Addr>()
                                .map(|_| ())
                                .map_err(|_| "IPv4 no válida".into()),
                        ),
                    }
                    chk(Field::Dns, validate_dns(&self.dns_list()));
                }
            }
            Screen::Host => {
                chk(Field::Hostname, validate_hostname(&self.hostname));
                chk(Field::Zone, validate_timezone(&self.zone));
            }
            Screen::Password => {
                chk(Field::Pw1, validate_password(&self.pw1));
                if self.pw1 != self.pw2 {
                    chk(Field::Pw2, Err("las contraseñas no coinciden".into()));
                }
                if !self.ssh.trim().is_empty() {
                    chk(Field::Ssh, validate_ssh_key(self.ssh.trim()));
                }
            }
            Screen::Confirm => {
                let name = self.selected_disk().map_or("", |d| d.name.as_str());
                if name.is_empty() || self.confirm != name {
                    chk(
                        Field::Confirm,
                        Err(format!("escribe exactamente «{name}» para confirmar")),
                    );
                }
            }
            _ => {}
        }
        e
    }

    fn goto(&mut self, s: Screen) {
        self.screen = s;
        self.focus = 0;
        self.errors.clear();
        self.confirm.clear();
    }

    fn step(&mut self, delta: isize) {
        let next = FLOW
            .iter()
            .position(|s| *s == self.screen)
            .and_then(|i| i.checked_add_signed(delta))
            .and_then(|n| FLOW.get(n).copied());
        if let Some(n) = next {
            self.goto(n);
        }
    }

    pub fn set_progress(&mut self, n: usize, total: usize, desc: &str) {
        self.progress = (n, total, desc.to_string());
    }

    pub fn finish(&mut self, r: Result<(), String>) {
        self.result = Some(r);
        self.goto(Screen::Done);
    }

    fn cycle(&mut self, f: Field, delta: isize) {
        fn wrap(i: usize, n: usize, d: isize) -> usize {
            if n == 0 {
                0
            } else {
                (i as isize + d).rem_euclid(n as isize) as usize
            }
        }
        match f {
            Field::Keyboard => self.keyboard = wrap(self.keyboard, KEYBOARDS.len(), delta),
            Field::SshPassword => self.ssh_password = !self.ssh_password,
            Field::Disk => self.disk = wrap(self.disk, self.disks.len(), delta),
            Field::Iface => {
                self.iface = wrap(self.iface, self.ifaces.len(), delta);
                self.prefill();
            }
            Field::Mode => {
                self.mode = if self.mode == Mode::Dhcp {
                    Mode::Static
                } else {
                    Mode::Dhcp
                };
            }
            Field::Zone => {
                let m = self.zone_matches();
                if !m.is_empty() {
                    let i = match m.iter().position(|z| *z == self.zone) {
                        Some(i) => wrap(i, m.len(), delta),
                        None if delta > 0 => 0,
                        None => m.len() - 1,
                    };
                    self.zone = m[i].to_string();
                }
            }
            _ => {}
        }
    }

    fn zone_matches(&self) -> Vec<&'static str> {
        let q = self.zone.to_lowercase();
        zones().filter(|z| z.to_lowercase().contains(&q)).collect()
    }

    pub fn on_key(&mut self, k: KeyEvent) -> Effect {
        if self.screen == Screen::Progress {
            return Effect::None;
        }
        if self.screen == Screen::Done {
            return if k.code == KeyCode::Enter {
                Effect::Finish
            } else {
                Effect::None
            };
        }
        let n = self.fields().len();
        let f = self.focused();
        match k.code {
            KeyCode::Esc => self.step(-1),
            KeyCode::Tab => self.focus = if n == 0 { 0 } else { (self.focus + 1) % n },
            KeyCode::BackTab => self.focus = if n == 0 { 0 } else { (self.focus + n - 1) % n },
            KeyCode::Up | KeyCode::Down | KeyCode::Left | KeyCode::Right => {
                let d = if matches!(k.code, KeyCode::Up | KeyCode::Left) {
                    -1
                } else {
                    1
                };
                match f {
                    Some(
                        f @ (Field::Keyboard
                        | Field::Disk
                        | Field::Iface
                        | Field::Mode
                        | Field::SshPassword
                        | Field::Zone),
                    ) => self.cycle(f, d),
                    _ if matches!(k.code, KeyCode::Up | KeyCode::Down) && n > 0 => {
                        self.focus = (self.focus as isize + d).rem_euclid(n as isize) as usize;
                    }
                    _ => {}
                }
            }
            KeyCode::Backspace => {
                if let Some(t) = f.and_then(|f| self.text_mut(f)) {
                    t.pop();
                    self.errors.clear();
                }
            }
            KeyCode::Char(c) if !k.modifiers.contains(KeyModifiers::CONTROL) => {
                if let Some(t) = f.and_then(|f| self.text_mut(f)) {
                    t.push(c);
                    self.errors.clear();
                }
            }
            KeyCode::Enter => {
                self.errors = self.validate();
                if !self.errors.is_empty() {
                    // Lo siguiente que se escriba va al campo que hay que corregir.
                    let first = self.errors[0].0;
                    if let Some(i) = self.fields().iter().position(|x| *x == first) {
                        self.focus = i;
                    }
                    return Effect::None;
                }
                match self.screen {
                    Screen::Keyboard => {
                        let l = KEYBOARDS[self.keyboard].to_string();
                        self.step(1);
                        return Effect::ApplyKeyboard(l);
                    }
                    Screen::Confirm => {
                        self.goto(Screen::Progress);
                        return Effect::StartInstall;
                    }
                    _ => self.step(1),
                }
            }
            _ => {}
        }
        Effect::None
    }

    fn title(&self) -> &'static str {
        match self.screen {
            Screen::Keyboard => "Teclado",
            Screen::Disk => "Disco de destino",
            Screen::Network => "Red",
            Screen::Host => "Nombre del equipo y zona horaria",
            Screen::Password => "Contraseña y clave SSH",
            Screen::Summary => "Resumen",
            Screen::Confirm => "Confirmar el borrado del disco",
            Screen::Progress => "Instalando",
            Screen::Done => "Fin",
        }
    }

    fn line(&self, f: Field, label: &str, value: &str) -> Vec<Line<'static>> {
        let focused = self.focused() == Some(f);
        let style = if focused {
            Style::new().add_modifier(Modifier::REVERSED)
        } else {
            Style::new()
        };
        let marker = if focused { "> " } else { "  " };
        // Cursor visible en el campo de texto activo: ahí va lo que se escribe.
        let cursor = if focused && Self::is_text(f) { "_" } else { "" };
        let mut v = vec![Line::styled(
            format!("{marker}{label}: {value}{cursor}"),
            style,
        )];
        for (ef, m) in &self.errors {
            if *ef == f {
                v.push(Line::styled(
                    format!("    {m}"),
                    Style::new().fg(Color::Red),
                ));
            }
        }
        v
    }

    fn done_lines(&self) -> Vec<Line<'static>> {
        let mut l: Vec<Line<'static>> = vec![];
        match &self.result {
            Some(Ok(())) => {
                let ip = if self.mode == Mode::Static {
                    self.address.split('/').next().unwrap_or("").to_string()
                } else {
                    self.ifaces
                        .get(self.iface)
                        .and_then(|i| i.ipv4.first())
                        .map_or("<ip>".to_string(), |a| {
                            a.split('/').next().unwrap_or("").to_string()
                        })
                };
                l.push(Line::styled(
                    "Instalación terminada.",
                    Style::new().fg(Color::Green),
                ));
                l.push("Retira el USB o el DVD y pulsa Enter para reiniciar.".into());
                l.push("".into());
                l.push(
                    format!("Web: https://{ip}:8443/  (usuario admin y la contraseña elegida)")
                        .into(),
                );
                l.push("Consola: usuario root y la misma contraseña. SSH: root, solo con la clave SSH.".into());
                l.push(
                    "Con DHCP la dirección puede cambiar: aparece en la consola del equipo.".into(),
                );
            }
            Some(Err(e)) => {
                l.push(Line::styled(
                    "La instalación ha fallado.",
                    Style::new().fg(Color::Red),
                ));
                l.extend(e.lines().map(|x| Line::from(x.to_string())));
                l.push("".into());
                l.push("Registro en /tmp/nidal-installer.log. Enter para salir.".into());
            }
            None => {}
        }
        l
    }

    fn body(&self) -> Vec<Line<'static>> {
        let mut l: Vec<Line<'static>> = vec![];
        let stars = |s: &str| "*".repeat(s.chars().count());
        match self.screen {
            Screen::Keyboard => {
                if let Some(n) = &self.notice {
                    l.push(Line::styled(
                        format!("Instalación desatendida no realizada: {n}"),
                        Style::new().fg(Color::Red),
                    ));
                }
                l.push("Elige la distribución del teclado (se aplica ahora, para teclear bien la contraseña).".into());
                l.push("".into());
                l.extend(self.line(
                    Field::Keyboard,
                    "Teclado",
                    &format!("< {} >", KEYBOARDS[self.keyboard]),
                ));
            }
            Screen::Disk => {
                l.push("Elige el disco donde instalar. Se borrará por completo.".into());
                l.push("".into());
                let v = self.selected_disk().map_or("(ninguno)".into(), |d| {
                    format!("< {} {} >", d.path, d.size_gb())
                });
                l.extend(self.line(Field::Disk, "Disco", &v));
                if let Some(d) = self.selected_disk() {
                    l.push(
                        format!(
                            "    Modelo: {}  Serie: {}  Transporte: {}",
                            d.model, d.serial, d.transport
                        )
                        .into(),
                    );
                    l.push("    Particiones actuales:".into());
                    for p in &d.partitions {
                        l.push(
                            format!(
                                "      {} {} {} {} MB",
                                p.path,
                                p.fstype.as_deref().unwrap_or("-"),
                                p.label.as_deref().unwrap_or(""),
                                p.size / 1_000_000
                            )
                            .into(),
                        );
                    }
                    if d.partitions.is_empty() {
                        l.push("      (sin particiones)".into());
                    }
                }
            }
            Screen::Network => {
                let v = self.ifaces.get(self.iface).map_or("(ninguna)".into(), |i| {
                    format!(
                        "< {} {} enlace={} IP={} >",
                        i.name,
                        i.mac,
                        if i.carrier { "sí" } else { "no" },
                        i.ipv4.join(",")
                    )
                });
                l.extend(self.line(Field::Iface, "Interfaz", &v));
                let m = if self.mode == Mode::Dhcp {
                    "DHCP"
                } else {
                    "IPv4 estática"
                };
                l.extend(self.line(Field::Mode, "Modo", &format!("< {m} >")));
                if self.mode == Mode::Static {
                    l.extend(self.line(
                        Field::Address,
                        "Dirección (a.b.c.d/prefijo)",
                        &self.address,
                    ));
                    l.extend(self.line(Field::Gateway, "Puerta de enlace", &self.gateway));
                    l.extend(self.line(
                        Field::Dns,
                        "DNS (1 a 3, separados por espacios)",
                        &self.dns,
                    ));
                }
            }
            Screen::Host => {
                l.extend(self.line(Field::Hostname, "Nombre del equipo (FQDN)", &self.hostname));
                l.extend(self.line(
                    Field::Zone,
                    "Zona horaria (escribe para filtrar, flechas para elegir)",
                    &self.zone,
                ));
                let m = self.zone_matches();
                l.extend(m.iter().take(6).map(|z| Line::from(format!("      {z}"))));
                if m.len() > 6 {
                    l.push(format!("      ... y {} más", m.len() - 6).into());
                }
            }
            Screen::Password => {
                l.push(
                    "Esta contraseña es la de root (consola) y la del usuario admin de la web."
                        .into(),
                );
                l.extend(self.line(
                    Field::Pw1,
                    "Contraseña (12 caracteres o más)",
                    &stars(&self.pw1),
                ));
                l.extend(self.line(Field::Pw2, "Repite la contraseña", &stars(&self.pw2)));
                l.extend(self.line(
                    Field::Ssh,
                    "Clave SSH pública (opcional, una línea)",
                    &self.ssh,
                ));
                let yes_no = if self.ssh_password { "sí" } else { "no" };
                l.extend(self.line(
                    Field::SshPassword,
                    "Entrar también por SSH con la contraseña",
                    &format!("< {yes_no} >"),
                ));
                let warning = if self.ssh_password {
                    "  Aviso: quien adivine esta contraseña controla el equipo desde la red."
                } else if self.ssh.trim().is_empty() {
                    "  Aviso: sin clave SSH solo se podrá entrar por la consola del equipo."
                } else {
                    ""
                };
                l.push(Line::styled(warning, Style::new().fg(Color::Yellow)));
            }
            Screen::Summary => {
                let a = self.answers();
                let net = match a.network.mode {
                    Mode::Dhcp => "DHCP".to_string(),
                    Mode::Static => format!(
                        "{} gw {}",
                        a.network.address.clone().unwrap_or_default(),
                        a.network.gateway.clone().unwrap_or_default()
                    ),
                };
                let disk = self
                    .selected_disk()
                    .map_or(String::new(), |d| format!("{} ({})", d.path, d.describe()));
                l.push(format!("Disco:      {disk}").into());
                l.push(format!("Teclado:    {}", a.keyboard).into());
                l.push(format!("Equipo:     {}   Zona: {}", a.hostname, a.timezone).into());
                l.push(format!("Red:        {} ({net})", a.network.interface).into());
                let k = if a.ssh_authorized_keys.is_empty() {
                    "ninguna"
                } else {
                    "sí"
                };
                let p = if a.ssh_password { "sí" } else { "no" };
                l.push(format!("SSH:        clave: {k}, contraseña: {p}").into());
                l.push("".into());
                l.push("Enter continúa a la confirmación. Esc vuelve.".into());
            }
            Screen::Confirm => {
                let d = self.selected_disk();
                let (name, path) = d.map_or((String::new(), String::new()), |d| {
                    (d.name.clone(), d.path.clone())
                });
                l.push(Line::styled(
                    format!(
                        "Se borrará TODO el contenido de {path} ({})",
                        d.map(Disk::describe).unwrap_or_default()
                    ),
                    Style::new().fg(Color::Red).add_modifier(Modifier::BOLD),
                ));
                for p in d.map(|d| d.partitions.as_slice()).unwrap_or_default() {
                    l.push(Line::styled(
                        format!(
                            "   {} {} {}",
                            p.path,
                            p.fstype.as_deref().unwrap_or("-"),
                            p.label.as_deref().unwrap_or("")
                        ),
                        Style::new().fg(Color::Red),
                    ));
                }
                l.push("".into());
                l.extend(self.line(
                    Field::Confirm,
                    &format!("Escribe «{name}» y pulsa Enter"),
                    &self.confirm,
                ));
            }
            Screen::Progress => {}
            Screen::Done => l = self.done_lines(),
        }
        l
    }

    pub fn draw(&self, f: &mut Frame) {
        let idx = FLOW
            .iter()
            .position(|s| *s == self.screen)
            .map_or(FLOW.len() + 1, |i| i + 1);
        let block = Block::default().borders(Borders::ALL).title(format!(
            " Instalador de Nidal - {} ({idx}/9) ",
            self.title()
        ));
        let [body, foot] =
            Layout::vertical([Constraint::Min(3), Constraint::Length(2)]).areas(f.area());
        let inner = block.inner(body);
        f.render_widget(block, body);
        if self.screen == Screen::Progress {
            let [a, b] = Layout::vertical([Constraint::Length(3), Constraint::Min(1)]).areas(inner);
            let (n, total, desc) = &self.progress;
            let ratio = (*n as f64 / (*total).max(1) as f64).min(1.0);
            f.render_widget(
                Gauge::default().ratio(ratio).label(format!("{n}/{total}")),
                a,
            );
            f.render_widget(Paragraph::new(desc.clone()), b);
        } else {
            f.render_widget(
                Paragraph::new(self.body()).wrap(Wrap { trim: false }),
                inner,
            );
        }
        let help = match self.screen {
            Screen::Progress => "Instalando, no apagues el equipo.",
            Screen::Done => "Enter: continuar",
            _ => {
                "Escribe en la línea marcada con >.  Tab o flechas arriba/abajo: otra línea.\nFlechas izquierda/derecha: cambiar opción.  Enter: siguiente.  Esc: volver."
            }
        };
        f.render_widget(Paragraph::new(help), foot);
    }
}

/// Aplica el teclado en el live (`/etc/default/keyboard` + `setupcon`).
pub fn apply_keyboard(layout: &str) {
    let conf = format!(
        "XKBMODEL=\"pc105\"\nXKBLAYOUT=\"{layout}\"\nXKBVARIANT=\"\"\nXKBOPTIONS=\"\"\nBACKSPACE=\"guess\"\n"
    );
    if std::fs::write("/etc/default/keyboard", conf).is_ok() {
        let _ = std::process::Command::new("setupcon")
            .args(["-k", "--force"])
            .status();
    }
}

pub enum Msg {
    Progress(usize, usize, String),
    Done(Result<(), String>),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Reboot,
    Failed,
    DryRun(String),
}

pub type StartFn<'a> =
    dyn FnMut(&Answers, mpsc::Sender<Msg>) -> Result<Option<String>, String> + 'a;

/// Bucle de la TUI. `start` recibe las respuestas al confirmar: devuelve el plan en texto con
/// `--dry-run` (`Ok(Some(texto))`) o lanza la instalación en un hilo (`Ok(None)`).
pub fn run(mut app: App, dry_run: bool, start: &mut StartFn) -> anyhow::Result<Outcome> {
    let (tx, rx) = mpsc::channel();
    let mut term = ratatui::init();
    // En una consola de Linux no hay pantalla alternativa: se borra lo que dejó el arranque.
    term.clear()?;
    let res = (|| -> anyhow::Result<Outcome> {
        loop {
            term.draw(|f| app.draw(f))?;
            while let Ok(m) = rx.try_recv() {
                match m {
                    Msg::Progress(n, t, d) => app.set_progress(n, t, &d),
                    Msg::Done(r) => app.finish(r),
                }
            }
            if !event::poll(Duration::from_millis(100))? {
                continue;
            }
            let Event::Key(k) = event::read()? else {
                continue;
            };
            if k.kind != KeyEventKind::Press {
                continue;
            }
            match app.on_key(k) {
                Effect::ApplyKeyboard(l) if !dry_run => apply_keyboard(&l),
                Effect::StartInstall => match start(&app.answers(), tx.clone()) {
                    Ok(Some(plan)) => return Ok(Outcome::DryRun(plan)),
                    Ok(None) => {}
                    Err(e) => app.finish(Err(e)),
                },
                Effect::Finish => {
                    return Ok(if matches!(app.result, Some(Ok(()))) {
                        Outcome::Reboot
                    } else {
                        Outcome::Failed
                    });
                }
                _ => {}
            }
        }
    })();
    ratatui::restore();
    res
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sysinfo::Partition;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn key(c: KeyCode) -> KeyEvent {
        KeyEvent::from(c)
    }
    fn type_str(a: &mut App, s: &str) {
        for c in s.chars() {
            a.on_key(key(KeyCode::Char(c)));
        }
    }
    fn clear(a: &mut App) {
        for _ in 0..60 {
            a.on_key(key(KeyCode::Backspace));
        }
    }
    fn disk(name: &str) -> Disk {
        Disk {
            name: name.into(),
            path: format!("/dev/{name}"),
            size: 500_107_862_016,
            model: "Samsung SSD 870".into(),
            serial: "S6PXNX0T123456".into(),
            transport: "sata".into(),
            partitions: vec![Partition {
                path: format!("/dev/{name}1"),
                size: 1 << 29,
                fstype: Some("vfat".into()),
                label: Some("EFI".into()),
            }],
        }
    }
    fn iface() -> Iface {
        Iface {
            name: "enp1s0".into(),
            mac: "aa:bb".into(),
            carrier: true,
            operstate: "up".into(),
            ipv4: vec!["10.0.2.15/24".into()],
        }
    }
    fn app() -> App {
        let hints = Hints {
            gateway: Some("10.0.2.2".into()),
            dns: vec!["10.0.2.3".into()],
        };
        App::new(vec![disk("sda"), disk("sdb")], vec![iface()], hints)
    }
    fn text(a: &App) -> String {
        let mut t = Terminal::new(TestBackend::new(110, 30)).unwrap();
        t.draw(|f| a.draw(f)).unwrap();
        let b = t.backend().buffer().clone();
        b.content()
            .chunks(110)
            .map(|r| r.iter().map(|c| c.symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }
    #[test]
    fn ssh_password_is_off_until_chosen() {
        let mut a = app();
        a.screen = Screen::Password;
        assert!(!a.answers().ssh_password && text(&a).contains("< no >"));
        for _ in 0..3 {
            a.on_key(key(KeyCode::Tab));
        }
        assert_eq!(a.focused(), Some(Field::SshPassword));
        a.on_key(key(KeyCode::Right));
        assert!(a.answers().ssh_password && text(&a).contains("controla el equipo"));
        a.screen = Screen::Summary;
        assert!(text(&a).contains("contraseña: sí"));
    }

    /// Lleva la TUI hasta la pantalla de confirmación con datos válidos.
    fn to_confirm(a: &mut App) {
        assert_eq!(
            a.on_key(key(KeyCode::Enter)),
            Effect::ApplyKeyboard("es".into())
        );
        a.on_key(key(KeyCode::Enter)); // disco
        a.on_key(key(KeyCode::Enter)); // red
        a.on_key(key(KeyCode::Enter)); // equipo
        type_str(a, "una-clave-larga-1");
        a.on_key(key(KeyCode::Tab));
        type_str(a, "una-clave-larga-1");
        a.on_key(key(KeyCode::Enter)); // contraseña
        a.on_key(key(KeyCode::Enter)); // resumen
        assert_eq!(a.screen, Screen::Confirm);
    }

    #[test]
    fn cannot_advance_with_invalid_fields() {
        let mut a = app();
        for _ in 0..3 {
            a.on_key(key(KeyCode::Enter));
        }
        assert_eq!(a.screen, Screen::Host);
        clear(&mut a);
        type_str(&mut a, "-malo");
        a.on_key(key(KeyCode::Enter));
        assert_eq!(a.screen, Screen::Host);
        assert!(text(&a).contains("etiqueta"));
        clear(&mut a);
        type_str(&mut a, "nidal");
        a.on_key(key(KeyCode::Enter));
        assert_eq!(a.screen, Screen::Password);
        type_str(&mut a, "corta");
        a.on_key(key(KeyCode::Enter));
        assert_eq!(a.screen, Screen::Password);
        clear(&mut a);
        type_str(&mut a, "una-clave-larga-1");
        a.on_key(key(KeyCode::Tab));
        type_str(&mut a, "otra-clave-larga-2");
        a.on_key(key(KeyCode::Enter));
        assert_eq!(a.screen, Screen::Password);
        let t = text(&a);
        assert!(t.contains("no coinciden") && !t.contains("una-clave-larga-1"));
    }

    #[test]
    fn no_disks_blocks() {
        let mut a = App::new(vec![], vec![iface()], Hints::default());
        a.on_key(key(KeyCode::Enter));
        a.on_key(key(KeyCode::Enter));
        assert_eq!(a.screen, Screen::Disk);
    }

    #[test]
    fn static_network_is_prefilled_and_validated() {
        let mut a = app();
        a.on_key(key(KeyCode::Enter));
        a.on_key(key(KeyCode::Enter));
        a.on_key(key(KeyCode::Tab));
        a.on_key(key(KeyCode::Right)); // modo -> estática
        let n = a.answers().network;
        assert_eq!(
            (n.address.as_deref(), n.gateway.as_deref()),
            (Some("10.0.2.15/24"), Some("10.0.2.2"))
        );
        assert_eq!(n.dns, ["10.0.2.3"]);
        a.on_key(key(KeyCode::Tab)); // dirección
        clear(&mut a);
        type_str(&mut a, "10.0.2.0/24");
        a.on_key(key(KeyCode::Enter));
        assert_eq!(a.screen, Screen::Network);
        clear(&mut a);
        type_str(&mut a, "10.0.2.15/24");
        a.on_key(key(KeyCode::Enter));
        assert_eq!(a.screen, Screen::Host);
    }

    #[test]
    fn a_failed_enter_focuses_the_field_to_fix() {
        let mut a = app();
        a.on_key(key(KeyCode::Enter));
        a.on_key(key(KeyCode::Enter));
        a.on_key(key(KeyCode::Tab));
        a.on_key(key(KeyCode::Right)); // modo -> estática; el foco sigue en «Modo»
        a.dns.clear();
        a.on_key(key(KeyCode::Enter));
        assert_eq!(a.focused(), Some(Field::Dns));
        type_str(&mut a, "1.1.1.1");
        assert_eq!(a.answers().network.dns, ["1.1.1.1"]);
        a.on_key(key(KeyCode::Enter));
        assert_eq!(a.screen, Screen::Host);
    }

    #[test]
    fn confirmation_needs_exact_disk_name() {
        let mut a = app();
        to_confirm(&mut a);
        for wrong in ["", "sd", "SDA", "/dev/sda", "sdb", "sda "] {
            clear(&mut a);
            type_str(&mut a, wrong);
            assert_eq!(a.on_key(key(KeyCode::Enter)), Effect::None, "{wrong}");
            assert_eq!(a.screen, Screen::Confirm);
        }
        clear(&mut a);
        type_str(&mut a, "sda");
        assert_eq!(a.on_key(key(KeyCode::Enter)), Effect::StartInstall);
        assert_eq!(a.screen, Screen::Progress);
        assert_eq!(a.answers().disk, PathBuf::from("/dev/sda"));
        // Las teclas se ignoran mientras instala.
        assert_eq!(a.on_key(key(KeyCode::Esc)), Effect::None);
        assert_eq!(a.screen, Screen::Progress);
    }

    #[test]
    fn confirm_screen_shows_model_size_and_partitions() {
        let mut a = app();
        to_confirm(&mut a);
        let t = text(&a);
        assert!(
            t.contains("Se borrará TODO el contenido de /dev/sda"),
            "{t}"
        );
        assert!(
            t.contains("Samsung SSD 870") && t.contains("500.1 GB") && t.contains("S6PXNX0T123456")
        );
        assert!(t.contains("/dev/sda1 vfat EFI") && t.contains("«sda»"));
    }

    #[test]
    fn answers_validate_and_hide_password() {
        let mut a = app();
        to_confirm(&mut a);
        a.answers().validate().unwrap();
        assert!(!format!("{:?}", a.answers()).contains("una-clave-larga-1"));
    }

    #[test]
    fn zone_filter_cycles_matches() {
        let mut a = app();
        for _ in 0..3 {
            a.on_key(key(KeyCode::Enter));
        }
        a.on_key(key(KeyCode::Tab));
        clear(&mut a);
        type_str(&mut a, "madrid");
        a.on_key(key(KeyCode::Down));
        assert_eq!(a.answers().timezone, "Europe/Madrid");
    }
}
