import type { Lang } from '#lib/i18n/index.svelte.ts';

type Text = Record<Lang, { title: string; body: string[] }>;

/** Ayuda de cada sección, en el orden en que sale en `/help`. */
export const HELP = {
	summary: {
		es: {
			title: 'Resumen',
			body: [
				'La salud del conjunto y la suma de CPU, memoria y disco de datos de todos los nodos que responden. «Hay avisos» quiere decir que a algún nodo le queda poco disco o memoria, o que alguna VM está en error.',
				'Las gráficas son del nodo de control: una muestra cada 5 segundos, la última hora.'
			]
		},
		en: {
			title: 'Summary',
			body: [
				'The health of the whole datacenter and the sum of CPU, memory and data disk of every node that responds. "There are warnings" means that a node is low on disk or memory, or that a VM is in error.',
				'The charts are those of the control node: one sample every 5 seconds, for the last hour.'
			]
		}
	},
	vms: {
		es: {
			title: 'Máquinas',
			body: [
				'El punto delante del nombre dice cómo está: lleno, en marcha; hueco, parada; dos barras, en pausa; una luna, hibernada; un aspa, con error. Al señalarlo, lo pone con palabras.',
				'Las acciones son iconos: su nombre sale al señalarlos o al llegar a ellos con el tabulador. Las que no caben están en los tres puntos.',
				'Marca varias para arrancarlas, apagarlas, reiniciarlas, pausarlas, reanudarlas o migrarlas a la vez. Solo cuentan las marcadas que están a la vista.',
				'«Apagar» se lo pide al sistema de la VM, que tiene 30 segundos, o 180 si se eligió Windows al crearla (se cambian en Opciones). «Forzar apagado» corta la corriente: lo que no se haya guardado se pierde.',
				'«Reiniciar» apaga la VM y la enciende otra vez, y así aplica los cambios de CPU y memoria que esperaban. «Forzar reinicio» es el botón de reset: ni avisa al sistema ni aplica cambios.',
				'«Memoria ocupada en el equipo» es la RAM del equipo que tiene cogida la VM, no la que usa su sistema por dentro. Windows toca toda la suya al arrancar y se queda cerca del total: es normal. Lo que usa de verdad se ve dentro, en su Administrador de tareas.',
				'«Hibernar» guarda la memoria de la VM junto a sus discos y la apaga; al encenderla sigue donde estaba. Mientras tanto no se pueden cambiar sus discos ni su hardware, salvo que descartes esa memoria.',
				'Cada VM tiene un número, que va delante de su nombre: 100 (web). No cambia al renombrarla, migrarla o restaurarla, y el de una borrada no se vuelve a dar solo.',
				'En la ficha de cada VM están su consola, su hardware, sus instantáneas, sus copias y su historial.'
			]
		},
		en: {
			title: 'Machines',
			body: [
				'The dot before the name tells its state: filled, running; hollow, stopped; two bars, paused; a moon, hibernated; a cross, in error. Point at it to read it in words.',
				'Actions are icons: their name shows when you point at them or reach them with the Tab key. The ones that do not fit are under the three dots.',
				'Select several to start, shut down, reboot, pause, resume or migrate them at once. Only the selected ones in view count.',
				'"Shut down" asks the system inside the VM, which has 30 seconds, or 180 if Windows was chosen when creating it (change it in Options). "Force stop" cuts the power: unsaved work is lost.',
				'"Reboot" shuts the VM down and starts it again, which applies the CPU and memory changes that were waiting. "Force reset" is the reset button: it neither warns the system nor applies changes.',
				'"Memory taken on the host" is the host RAM the VM holds, not what its system uses inside. Windows touches all of its RAM when it starts and stays close to the total: that is normal. What it really uses is shown inside, in its Task Manager.',
				'"Hibernate" saves the memory of the VM next to its disks and powers it off; when started, it carries on where it was. Meanwhile its disks and hardware cannot be changed, unless you discard that memory.',
				'Each VM has a number, shown before its name: 100 (web). It does not change when you rename, migrate or restore the VM, and that of a deleted one is not given again by itself.',
				'The page of each VM has its console, hardware, snapshots, backups and history.'
			]
		}
	},
	create: {
		es: {
			title: 'Crear una VM',
			body: [
				'Desde una imagen cloud, Nidal deja puestos el usuario, tus claves SSH y la red. Desde una ISO, instalas el sistema tú, por la consola.',
				'Para Windows sin los drivers de virtio, elige disco SATA y tarjeta e1000. Windows 11 pide UEFI, Secure Boot y TPM.'
			]
		},
		en: {
			title: 'Create a VM',
			body: [
				'From a cloud image, Nidal sets up the user, your SSH keys and the network. From an ISO, you install the system yourself, through the console.',
				'For Windows without the virtio drivers, choose a SATA disk and an e1000 NIC. Windows 11 needs UEFI, Secure Boot and a TPM.'
			]
		}
	},
	tasks: {
		es: { title: 'Tareas y eventos', body: ['Las tareas son las operaciones largas: descargas, copias, clonados o migraciones. Al abrir una se ve su registro, y muchas se pueden cancelar. Arriba se filtran por fecha, tipo, estado, usuario o VM, y el registro de cada una se puede descargar.', 'Los eventos del panel inferior son todas las acciones sobre las VMs que puedes ver, con quién las hizo. Si pone «Nidal», las hizo él solo.'] },
		en: { title: 'Tasks and events', body: ['Tasks are the long operations: downloads, backups, clones or migrations. Opening one shows its log, and many can be cancelled. At the top you can filter them by date, type, state, user or VM, and the log of each one can be downloaded.', 'The events in the bottom panel are all the actions on the VMs you can see, with who did them. If it says "Nidal", it did them by itself.'] }
	},
	nodes: {
		es: { title: 'Nodos', body: ['«Unir un nodo» da un texto de un solo uso, que caduca en una hora, para pegarlo en la web del equipo nuevo: en «Nodos», «Unir este equipo a otro Nidal». También se puede hacer por consola.', 'Un equipo unido así deja de tener web propia. Para que vuelva a ser independiente, quítalo aquí y, en él, borra como root la carpeta /var/lib/nidal/node y reinicia el servicio nidal-server: recupera sus usuarios y ajustes.', 'Un nodo que no contesta sale en rojo con la hora desde la que calla. Sus VMs pueden seguir funcionando: lo que falta es el contacto.'] },
		en: { title: 'Nodes', body: ['"Join a node" gives a single-use text, valid for one hour, to paste on the web page of the new machine: in "Nodes", "Join this machine to another Nidal". It can also be done from the console.', 'A machine joined like this no longer has its own web page. To make it independent again, remove it here and, on it, delete the folder /var/lib/nidal/node as root and restart the nidal-server service: it gets its users and settings back.', 'A node that does not answer is shown in red with the time it went silent. Its VMs may still be running: what is missing is the contact.'] }
	},
	disks: {
		es: { title: 'Discos físicos', body: ['Los discos del equipo, en qué se usan y lo que dicen de su salud (S.M.A.R.T.). Si uno sale como «Falla», copia lo que tengas en él y cámbialo cuanto antes.', 'El desgaste es la vida gastada de un SSD: al 100 % ha escrito todo lo que el fabricante garantiza. En los detalles, un valor más bajo es peor, y al llegar al umbral el disco se da por malo.', 'En un disco vacío, «Crear almacén» hace un LVM-thin para discos de VMs o una carpeta para copias. Un disco con particiones o datos no lo ofrece: Nidal no borra discos.', 'En «LVM-thin» y «Carpetas» se ve lo que ocupa cada almacén. Uno creado por Nidal se puede quitar si está vacío, y su disco vuelve a servir para otra cosa.'] },
		en: { title: 'Physical disks', body: ['The disks of the host, what they are used for and what they say about their health (S.M.A.R.T.). If one shows as "Failing", copy what you have on it and replace it as soon as you can.', 'Wear is the life an SSD has used up: at 100% it has written all the manufacturer guarantees. In the details, a lower value is worse, and when it reaches the threshold the disk is considered bad.', 'On an empty disk, "Create store" makes an LVM-thin store for VM disks or a folder for backups. A disk with partitions or data does not offer it: Nidal does not erase disks.', '"LVM-thin" and "Folders" show how full each store is. One created by Nidal can be removed while empty, and its disk can be used for something else again.'] }
	},
	folders: {
		es: { title: 'Carpetas compartidas', body: ['Una carpeta del equipo que varias VMs pueden usar a la vez, sin red. Aquí se elige cuáles se ofrecen; en «Hardware» de cada VM, con ella apagada, se añaden, para leer y escribir o solo para leer.', 'Dentro de un Linux se monta con «mount -t virtiofs NOMBRE /mnt»; para que quede fija, la línea «NOMBRE /mnt virtiofs defaults,nofail 0 0» en /etc/fstab. Windows necesita WinFsp y los controladores virtio-win.', 'Quien es root en la VM lo es también en esa carpeta: puede cambiar y borrar cualquier fichero suyo, sea de quien sea. Fuera de ella no llega. Las carpetas del sistema del equipo no se pueden compartir.', 'Con una carpeta, la VM no se puede hibernar, llevar a otro nodo ni tener alta disponibilidad, y su RAM solo cambia con ella apagada. Las copias de la VM no llevan lo que hay en la carpeta.'] },
		en: { title: 'Shared folders', body: ['A folder of the host that several VMs can use at once, without the network. Here you choose which ones are offered; in "Hardware" of each VM, with it off, you add them, to read and write or only to read.', 'Inside Linux it is mounted with "mount -t virtiofs NAME /mnt"; to keep it, the line "NAME /mnt virtiofs defaults,nofail 0 0" in /etc/fstab. Windows needs WinFsp and the virtio-win drivers.', 'Whoever is root in the VM is also root in that folder: they can change and delete any file in it, whoever owns it. They cannot get out of it. The system folders of the host cannot be shared.', 'With a folder, the VM cannot be hibernated, moved to another node or have high availability, and its RAM only changes with it off. The backups of the VM do not include what is in the folder.'] }
	},
	pci: {
		es: { title: 'Dispositivos PCI', body: ['Las tarjetas del equipo: gráficas, controladoras, tarjetas de red. Por ahora solo se ven; todavía no se pueden dar a una VM.', 'El grupo IOMMU dice qué dispositivos van siempre juntos. Si no sale ninguno, el IOMMU está desactivado: se activa en la BIOS o UEFI (AMD-Vi o VT-d) y, en algunos equipos con Intel, también con «intel_iommu=on» al arrancar.'] },
		en: { title: 'PCI devices', body: ['The cards of the host: graphics, controllers, network cards. For now they are only shown; they cannot be given to a VM yet.', 'The IOMMU group says which devices always go together. If none shows, the IOMMU is off: turn it on in the BIOS or UEFI (AMD-Vi or VT-d) and, on some Intel machines, also with "intel_iommu=on" at boot.'] }
	},
	system: {
		es: { title: 'Sistema', body: ['Los servicios de Nidal en el equipo. Reiniciarlos no apaga ninguna VM, pero espera a que no haya tareas en marcha. Debajo están los del sistema que Nidal necesita: algunos se pueden parar, pero nunca el SSH ni la red.', 'El registro es el del equipo: lo de Nidal y sus VMs o, si lo eliges, todo. Solo lo ve quien puede cambiar el nodo.', 'Reiniciar o apagar el equipo apaga antes sus VMs, en su orden y con su plazo. Se confirma escribiendo el nombre del equipo.', 'La hora y el DNS son los del equipo, no los de sus VMs. Con algún servidor DNS puesto, el equipo pregunta solo a esos.', 'El acceso SSH solo lo ve un administrador. Lo más seguro es entrar con una llave: crea una aquí o añade la tuya. Cada cambio queda en «Tareas».', 'En «Opciones» se elige cuánto espera el equipo al arrancar antes de encender sus VMs, y la dirección MAC con la que otro nodo puede encenderlo por la red.', 'El «Fichero hosts» son nombres que solo conoce este equipo. Nidal no deja quitar los que necesita para funcionar.', 'En «Red del equipo» se cambian la IP, los puentes, las VLAN y las uniones de tarjetas; en «Cortafuegos del equipo», quién puede entrar. Los dos se ponen a prueba un minuto: si no los confirmas, el equipo vuelve solo a lo de antes, aunque se reinicie. Si aun así te quedas sin red, en la pantalla del equipo, como root: nidal-server --recover-network.'] },
		en: { title: 'System', body: ['The Nidal services on the host. Restarting them does not shut down any VM, but it waits until no tasks are running. Below are the system ones that Nidal needs: some can be stopped, but never SSH or the network.', 'The log is that of the host: Nidal and its VMs or, if you choose so, everything. Only those who can change the node see it.', 'Rebooting or powering off the host shuts down its VMs first, in their order and with their time. You confirm it by typing the name of the host.', 'The time and the DNS are those of the host, not of its VMs. With any DNS server set, the host asks only those.', 'Only an administrator sees the SSH access. A key is the safest way in: create one here or add yours. Each change shows in "Tasks".', 'In "Options" you choose how long the host waits at boot before starting its VMs, and the MAC address with which another node can wake it over the network.', 'The "Hosts file" holds names only this host knows. Nidal does not let you remove the ones it needs to work.', 'In "Host network" you change the IP, the bridges, the VLANs and the bonds; in "Host firewall", who can get in. Both are on trial for one minute: if you do not confirm them, the host goes back by itself to what it had, even after a reboot. If you still end up without network, on the screen of the host, as root: nidal-server --recover-network.'] }
	},
	updates: {
		es: { title: 'Actualizaciones', body: ['Las actualizaciones de Debian de este equipo. Un equipo instalado con la ISO ya instala por su cuenta, cada día, las de seguridad y casi todas las demás; aquí se ven las que falten y se instalan cuando quieras.', 'No quitan ningún paquete ni apagan las VMs. Un kernel nuevo no se usa hasta reiniciar el equipo, y mientras se instalan no se puede reiniciar ni apagar desde Nidal.', '«Cambios» enseña lo nuevo de un paquete desde la versión instalada; se descarga de Debian al pedirlo.'] },
		en: { title: 'Updates', body: ['The Debian updates of this host. A host installed from the ISO already installs the security ones and most of the others by itself, every day; here you see those still pending and install them whenever you want.', 'They do not remove any package or shut down the VMs. A new kernel is not used until the host reboots, and while they are being installed you cannot reboot or power off the host from Nidal.', '"Changes" shows what is new in a package since the installed version; it is downloaded from Debian when you ask.'] }
	},
	users: {
		es: { title: 'Usuarios, grupos y roles', body: ['Un rol es un conjunto de privilegios. Se asigna a un usuario o a un grupo, para todo o para una sola VM, y quien está en un grupo suma los roles de este.', 'Para usar una VM hace falta al menos VM.Audit. Gestionar usuarios solo lo da Administrator.', 'Un usuario se puede desactivar, o ponerle un último día: deja de entrar y sus tokens dejan de valer, pero no pierde sus roles. Siempre tiene que quedar un administrador activo que no caduque.', 'Con doble factor, además de la contraseña hace falta un código del teléfono. Cada uno lo activa en «Mi cuenta». Los tokens de API no lo piden. Si alguien pierde el teléfono y sus claves de recuperación, un administrador se lo quita en «Usuarios»; si es el único administrador, se quita en el propio equipo, como root, con «nidal-server --remove-2fa admin».'] },
		en: { title: 'Users, groups and roles', body: ['A role is a set of privileges. It is given to a user or a group, for everything or for a single VM, and members of a group add its roles to their own.', 'Using a VM needs at least VM.Audit. Only Administrator can manage users.', 'A user can be disabled or given a last day: they can no longer log in and their tokens stop working, but they keep their roles. There must always be an active administrator that does not expire.', 'With two-factor authentication, logging in takes a code from the phone besides the password. Each user enables it in "My account". API tokens do not ask for it. If somebody loses the phone and their recovery codes, an administrator removes it in "Users"; if it is the only administrator, it is removed on the host itself, as root, with "nidal-server --remove-2fa admin".'] }
	},
	tokens: {
		es: { title: 'Tokens de API', body: ['Un token deja que un programa use Nidal en nombre de un usuario sin su contraseña: puede hacer lo mismo que él. Se envía en la cabecera «Authorization: Bearer».', 'Solo se ve al crearlo, porque Nidal no lo guarda. Si se pierde o se filtra, revócalo y crea otro: deja de valer al momento.', 'Con un último día deja de valer al acabar ese día. Uno que caduca no puede crear ni cambiar tokens, ni la contraseña de su usuario.'] },
		en: { title: 'API tokens', body: ['A token lets a program use Nidal on behalf of a user without their password: it can do the same as them. It is sent in the "Authorization: Bearer" header.', 'It is only shown when created, because Nidal does not store it. If it is lost or leaked, revoke it and create another one: it stops working at once.', 'With a last day, it stops working once that day is over. One that expires cannot create or change tokens, nor change the password of its user.'] }
	},
	quota: {
		es: { title: 'Cuotas', body: ['Un tope a la CPU, la RAM y el disco que se pueden asignar entre todas las VMs, encendidas o no. Al llegar a él no se pueden crear ni agrandar más; reducir y borrar, siempre.'] },
		en: { title: 'Quotas', body: ['A limit on the CPU, RAM and disk that can be assigned across all VMs, running or not. Once reached, no more can be created or enlarged; shrinking and deleting always work.'] }
	},
	firewall: {
		es: { title: 'Cortafuegos', body: ['Estas reglas van delante de las propias de cada VM que tiene el cortafuegos activado, y gana la primera que coincide. Las de una sola VM, y activarlo, están en su ficha.', 'Un grupo es un conjunto de reglas con nombre que se marca en el cortafuegos de varias VMs: al cambiarlo, cambia en todas. Se mira detrás de las reglas propias, así que una regla de la VM puede ser una excepción.', 'Una lista reúne direcciones con un nombre, y una regla la usa como origen o destino, por ejemplo @oficina. Ni un grupo ni una lista se pueden borrar mientras se usen.'] },
		en: { title: 'Firewall', body: ['These rules go before the own rules of each VM that has its firewall enabled, and the first match wins. Those of a single VM, and enabling it, are on its page.', 'A group is a named set of rules that you tick in the firewall of several VMs: change it and it changes in all of them. It goes after the own rules, so a rule of the VM can be an exception.', 'A list gathers addresses under a name, and a rule uses it as source or destination, for example @office. Neither a group nor a list can be deleted while in use.'] }
	},
	network: {
		es: { title: 'Redes', body: ['Red interna: Nidal reparte las IPs y las VMs salen a Internet por el host. Cada nodo tiene la suya, así que dos VMs en nodos distintos no se ven por ella.', 'Red local (puente): las VMs son un equipo más de tu red física. Una VLAN va por ese mismo cable, y el switch tiene que llevarla etiquetada.'] },
		en: { title: 'Networks', body: ['Internal network: Nidal hands out the IPs and VMs reach the Internet through the host. Each node has its own, so two VMs on different nodes do not see each other through it.', 'Local network (bridge): VMs are just another machine on your physical network. A VLAN uses that same cable, and the switch must carry it tagged.'] }
	},
	stores: {
		es: { title: 'Almacenes', body: ['Dónde se guarda todo: la carpeta de cada nodo, sus pools de LVM-thin y sus discos para copias, y los almacenes NFS y S3, que son de todos los nodos.', 'Un NFS o un S3 que algún nodo no pueda usar dice en cuál y por qué. Nidal lo vuelve a intentar solo cada medio minuto.', 'Quitar un almacén no borra lo que haya en él, y no se puede mientras tenga discos de VMs, copias o tareas programadas.', 'Desactivar un almacén lo desmonta de todos los nodos sin borrar nada: para apagar el NAS, o para cambiar su dirección.'] },
		en: { title: 'Stores', body: ['Where everything is kept: the folder of each node, its LVM-thin pools and its disks for backups, and the NFS and S3 stores, which belong to all nodes.', 'An NFS or S3 store that some node cannot use says which one and why. Nidal tries again by itself every half minute.', 'Removing a store does not delete what is in it, and it cannot be done while it holds VM disks, backups or scheduled jobs.', 'Disabling a store unmounts it from all nodes and deletes nothing: to power off the NAS, or to change its address.'] }
	},
	backups: {
		es: { title: 'Copias', body: ['Se hacen con la VM encendida y guardan todos sus discos. Con el QEMU Guest Agent dentro de la VM salen más limpias: congela un instante sus sistemas de ficheros.', 'Una copia en el mismo host no te salva si se rompe el host: usa un almacén NFS o S3. Y comprueba las copias de vez en cuando.', 'Las del almacén «local» están en /var/lib/nidal/backups de cada nodo.', 'Una copia se puede restaurar sobre su máquina, apagada, o como una nueva, que no toca la original y sirve aunque se haya borrado. «A imagen» crea una imagen con uno de sus discos.', '«Comprobar» lee la copia entera, y las anteriores de las que parte, para saber si se puede restaurar.'] },
		en: { title: 'Backups', body: ['They are made with the VM running and include all its disks. With the QEMU Guest Agent inside the VM they are cleaner: it freezes the filesystems for a moment.', 'A backup on the same host does not help if the host breaks: use an NFS or S3 store. And verify your backups now and then.', 'Those in the "local" store are in /var/lib/nidal/backups on each node.', 'A backup can be restored over its machine, powered off, or as a new one, which leaves the original alone and works even if it was deleted. "To image" makes an image from one of its disks.', '"Verify" reads the whole backup, and the earlier ones it builds on, to know whether it can be restored.'] }
	},
	ha: {
		es: { title: 'Alta disponibilidad', body: ['Protege una VM de que se rompa su nodo: si deja de responder 2 minutos, Nidal la enciende en otro. La VM arranca de nuevo, como tras un corte de luz.', 'Hacen falta dos nodos y los discos en un almacén compartido, o una réplica de la VM en otro nodo: entonces se pierde lo escrito desde la última. El nodo de control es el que recupera a los demás: si cae él, no se recupera nada.', 'Un nodo aislado apaga sus VMs protegidas al minuto, para que no estén en marcha en dos sitios. Con un watchdog también funciona si se cuelga el equipo.', 'Las reglas de afinidad dicen a qué nodos puede ir una VM al recuperarla, y cuáles van juntas o separadas: por ejemplo, dos servidores que se sustituyen, en nodos distintos.'] },
		en: { title: 'High availability', body: ['It protects a VM from its node breaking: if the node stops responding for 2 minutes, Nidal starts the VM on another one. The VM boots again, as after a power cut.', 'You need two nodes and the disks on a shared store, or a replica of the VM on another node: then whatever was written after the last one is lost. The control node is the one that recovers the others: if it goes down, nothing is recovered.', 'An isolated node shuts down its protected VMs after a minute, so that they never run in two places. With a watchdog it also works if the host hangs.', 'Affinity rules say which nodes a VM can go to when it is recovered, and which VMs go together or apart: for example, two servers that stand in for each other, on different nodes.'] }
	},
	replicas: {
		es: { title: 'Réplica', body: ['Guarda en otro nodo una copia reciente de los discos de una VM, sin almacén compartido. La primera viaja entera; después, con la VM en marcha, solo lo que cambió. Al apagarla y al volver a encenderla, los dos nodos comparan sus discos: tarda más, pero tampoco viaja entera.', 'Si el nodo de la VM lleva un minuto sin responder, «Encender aquí» la arranca en el otro como tras un corte de luz, con los discos de la última réplica. Comprueba antes que el nodo está apagado de verdad.', 'Para que se encienda sola, activa la alta disponibilidad de la VM: su nodo, si se queda aislado, la apaga antes. Solo lo hace con una réplica reciente, de menos de una hora o de tres periodos; si es más vieja, decides tú.', 'Al volver, el nodo averiado para su VM y aparta sus discos en /var/lib/nidal/replaced, por si tienen algo que no llegó a copiarse. Bórralos tú cuando no te hagan falta: ocupan sitio. Desde entonces guarda él la réplica.', 'Migrar la VM al nodo que guarda su réplica es más rápido: solo viaja lo que falta. Desde entonces, la réplica la guarda el nodo que deja.', 'Una réplica no sustituye a las copias de seguridad: lo que borres en la VM se borra también en ella. Las VMs del nodo de control se pueden replicar, pero si cae él no hay web desde la que encenderlas.'] },
		en: { title: 'Replication', body: ['It keeps a recent copy of the disks of a VM on another node, without a shared store. The first one is a full copy; then, while the VM runs, only what changed. When it is shut down, and when it is started again, both nodes compare their disks: it takes longer, but it is not a full copy either.', 'If the node of the VM has not responded for a minute, "Start here" boots it on the other one, as after a power cut, with the disks of the last replica. Check first that the node is really off.', 'To have it start by itself, enable high availability on the VM: its node, if isolated, shuts it down first. It only does so with a recent replica, less than an hour or three periods old; if it is older, you decide.', 'When it comes back, the broken node stops its VM and puts its disks aside in /var/lib/nidal/replaced, in case they have something that was not copied. Delete them yourself when you no longer need them: they take up space. From then on it keeps the replica.', 'Migrating the VM to the node that keeps its replica is faster: only what is missing is sent. From then on, the node it leaves keeps the replica.', 'A replica does not replace backups: what you delete in the VM is deleted in it too. The VMs of the control node can be replicated, but if that node goes down there is no web page to start them from.'] }
	},
	notifications: {
		es: { title: 'Avisos', body: ['Nidal avisa de cada tarea que falla (también las copias), de un nodo que deja de responder o vuelve, de su watchdog y de la falta de disco o de memoria. Cada destino activo recibe los avisos que tenga marcados.', 'Un webhook recibe un POST en JSON, con el texto en «text»: sirve tal cual para Slack o Mattermost. En Gotify, crea una aplicación y copia su clave. Para el correo (SMTP) hacen falta los datos de tu proveedor; muchos piden una contraseña de aplicación, no la de tu cuenta.', 'Usa «Probar» al crear un destino: un aviso que no se puede enviar solo deja rastro en el registro del servidor.'] },
		en: { title: 'Notifications', body: ['Nidal notifies you of each task that fails (backups too), of a node that stops responding or comes back, of its watchdog and of low disk or memory. Each enabled target gets the notices selected for it.', 'A webhook gets a JSON POST, with the message in "text": it works as is for Slack or Mattermost. In Gotify, create an application and copy its token. Mail (SMTP) needs the details of your provider; many ask for an app password, not the one of your account.', 'Use "Test" when you create a target: a notice that cannot be sent only leaves a trace in the server log.'] }
	},
	certificate: {
		es: { title: 'Certificado', body: ['Nidal hace su propio certificado, y el navegador avisa porque no conoce a quien lo firma. Se arregla instalando su CA, el fichero /var/lib/nidal/tls/ca.pem, en tu equipo, o poniendo aquí un certificado de una autoridad que el navegador conozca.', 'El que pongas sale al entrar por uno de sus nombres, como https://nidal.midominio.es:8443. Por la IP sigue saliendo el de Nidal: de él se fían la CLI y los equipos que se unen.', 'Con «Certificado automático», Nidal lo pide a Let\'s Encrypt y lo renueva solo, con un dominio de DuckDNS o de Cloudflare. Si falla, sigue el que hay, se reintenta y se avisa por «Avisos». Uno puesto a mano no se renueva: antes de que caduque, pon el nuevo aquí o con PUT /api/certificate desde el programa que lo renueve.'] },
		en: { title: 'Certificate', body: ['Nidal makes its own certificate, and the browser warns you because it does not know who signs it. You can fix it by installing its CA, the file /var/lib/nidal/tls/ca.pem, on your computer, or by setting here a certificate from an authority the browser knows.', 'The one you set is shown when you enter through one of its names, such as https://nidal.mydomain.com:8443. Through the IP the Nidal one is still shown: the CLI and the machines that join trust it.', 'With "Automatic certificate", Nidal asks Let\'s Encrypt for it and renews it by itself, with a DuckDNS or Cloudflare domain. If that fails, the current one stays, it is tried again and you get a notice through "Notifications". One set by hand is not renewed: before it expires, set the new one here or with PUT /api/certificate from the program that renews it.'] }
	},
	metrics: {
		es: { title: 'Servidores de métricas', body: ['Cada 10 segundos Nidal manda a cada servidor activo el uso de cada nodo y de cada VM en marcha, por ejemplo para verlo en Grafana. Las gráficas de Nidal no dependen de ellos.', 'InfluxDB: la versión 2 o 3, o algo que acepte su API de escritura v2. La clave solo necesita permiso para escribir en ese bucket. Las medidas son nidal_node y nidal_vm. Graphite: texto por TCP, en rutas como nidal.vm.web.cpu_pct, sin cifrar ni clave: úsalo solo en tu red.', 'Lo que un servidor no recibe mientras está caído se pierde.'] },
		en: { title: 'Metric servers', body: ['Every 10 seconds Nidal sends each enabled server the usage of each node and each running VM, for example to see it in Grafana. The Nidal charts do not depend on them.', 'InfluxDB: version 2 or 3, or anything that accepts its v2 write API. The token only needs permission to write to that bucket. The measurements are nidal_node and nidal_vm. Graphite: plain text over TCP, in paths such as nidal.vm.web.cpu_pct, with no encryption or key: use it only on your own network.', 'Whatever a server does not receive while it is down is lost.'] }
	},
	containers: {
		es: { title: 'Contenedores (en pruebas)', body: ['Un contenedor es un Linux que comparte el núcleo del nodo: arranca en segundos y gasta mucho menos que una VM, pero aísla menos. Para algo que no sea de fiar, o para Windows, usa una VM. Todos son sin privilegios: el root de dentro no es nadie en el nodo.', 'Sale de una plantilla: Debian, Ubuntu y Alpine se bajan desde el propio asistente. Lleva la contraseña de root que pongas, que Nidal no guarda. Las plantillas no traen servidor SSH: si pones una clave, se instala en el primer arranque, y eso necesita internet.', 'Comparte con las VMs los números, las etiquetas, los permisos, las cuotas y el cortafuegos. CPU, RAM e intercambio cambian al momento; el disco solo crece, y con el contenedor apagado.', 'Al encenderlo, Nidal escribe dentro el nombre, la red y el DNS. Si prefieres llevarlos tú, crea dentro el fichero /etc/nidal-manual.', 'Sus copias, instantáneas y clones son como los de una VM, también en marcha. Se le pueden dar hasta tres discos más, cada uno en su carpeta, y carpetas compartidas del nodo, que salen en /mnt.', 'Para moverlo a otro nodo, Nidal lo apaga, copia sus discos y lo enciende allí. La réplica, la alta disponibilidad y las reglas de afinidad son las de las VMs. Dentro se puede usar Docker, con el anidamiento puesto, que es como viene.'] },
		en: { title: 'Containers (in testing)', body: ['A container is a Linux that shares the kernel of the node: it starts in seconds and uses far less than a VM, but it isolates less. For anything you do not trust, or for Windows, use a VM. All of them are unprivileged: root inside is nobody on the node.', 'It comes from a template: Debian, Ubuntu and Alpine are downloaded from the wizard itself. It gets the root password you set, which Nidal does not keep. Templates do not include an SSH server: if you set a key, it is installed on the first boot, which needs internet access.', 'It shares numbers, tags, permissions, quotas and the firewall with the VMs. CPU, RAM and swap change right away; the disk only grows, and with the container off.', 'When it starts, Nidal writes its name, network and DNS inside. If you prefer to manage them yourself, create the file /etc/nidal-manual inside.', 'Its backups, snapshots and clones are like those of a VM, also while running. It can have up to three more disks, each in its own folder, and shared folders of the node, which show up in /mnt.', 'To move it to another node, Nidal shuts it down, copies its disks and starts it there. Replication, high availability and affinity rules are those of the VMs. Docker works inside, with nesting on, which is the default.'] }
	},
	images: {
		es: { title: 'Imágenes', body: ['Las imágenes cloud son discos ya instalados de los que salen VMs nuevas; las ISOs se usan como CD. Cada nodo tiene las suyas.', 'Con un clic se descargan Ubuntu y Debian de su web oficial, en su última versión y con su suma comprobada. Por URL sirve cualquier ISO o disco.', 'También se puede importar un disco: una imagen cloud que ya tengas o el de otra plataforma, como un .vmdk o una OVA de un solo disco.'] },
		en: { title: 'Images', body: ['Cloud images are already installed disks that new VMs come from; ISOs are used as CDs. Each node has its own.', 'One click downloads Ubuntu and Debian from their official website, in the latest version and with the checksum verified. By URL, any ISO or disk will do.', 'You can also import a disk: a cloud image you already have or one from another platform, such as a .vmdk or an OVA with a single disk.'] }
	}
} as const satisfies Record<string, Text>;

export type HelpId = keyof typeof HELP;

const PAGES: Record<string, HelpId> = {
	'': 'summary',
	vms: 'vms',
	containers: 'containers',
	tasks: 'tasks',
	nodes: 'nodes',
	disks: 'disks',
	folders: 'folders',
	pci: 'pci',
	system: 'system',
	updates: 'updates',
	users: 'users',
	groups: 'users',
	roles: 'users',
	permissions: 'users',
	tokens: 'tokens',
	account: 'users',
	quota: 'quota',
	firewall: 'firewall',
	'firewall-groups': 'firewall',
	network: 'network',
	stores: 'stores',
	backups: 'backups',
	ha: 'ha',
	replicas: 'replicas',
	notifications: 'notifications',
	'metric-servers': 'metrics',
	certificate: 'certificate',
	images: 'images'
};

/** Dirección de la ayuda de la página en la que se está; sin apartado propio, la ayuda entera. */
export function helpHref(pathname: string): string {
	const [, section, sub] = pathname.split('/');
	const id = section === 'vms' && sub === 'new' ? 'create' : PAGES[section];
	return id ? `/help#${id}` : '/help';
}
