import { chromium } from 'playwright';
const base = process.env.BASE, pass = process.env.PASS;
const browser = await chromium.launch();
const ctx = await browser.newContext({ ignoreHTTPSErrors: true, locale: 'es-ES', viewport: { width: 1200, height: 900 } });
const page = await ctx.newPage();
const problems = [];
page.on('console', (m) => { if (['error', 'warning'].includes(m.type())) problems.push(`${m.type()}: ${m.text()}`); });
page.on('pageerror', (e) => problems.push(`pageerror: ${e.message}`));
const step = (s) => console.log('==', s);

step('login');
await page.goto(base + '/vms');
await page.waitForURL('**/login');
await page.getByLabel('Contraseña').fill('mala');
await page.getByRole('button', { name: 'Entrar' }).click();
await page.getByText('Usuario o contraseña incorrectos').waitFor();
await page.getByLabel('Contraseña').fill(pass);
await page.getByRole('button', { name: 'Entrar' }).click();
await page.getByRole('heading', { name: 'Panel' }).waitFor();
await page.getByText('Datos en vivo').waitFor({ timeout: 15000 });
step('panel ok');

await page.getByRole('link', { name: 'VMs', exact: true }).click();
await page.getByText('No hay máquinas virtuales').waitFor();

step('wizard');
await page.getByRole('link', { name: 'Crear VM' }).first().click();
await page.getByLabel('Imagen', { exact: true }).selectOption('debian-13');
await page.getByRole('button', { name: 'Siguiente' }).click();
await page.getByLabel('Nombre (opcional)').fill('ui-test');
await page.getByRole('button', { name: 'Siguiente' }).click();
await page.getByLabel(/Claves SSH/).fill('ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dJmIhp5Gt test@x');
await page.getByRole('button', { name: 'Siguiente' }).click();
await page.getByRole('button', { name: 'Crear VM' }).click();
await page.waitForURL(/\/vms\/[0-9a-f-]+$/);
step('detalle ' + page.url());
await page.getByRole('button', { name: 'Arrancar' }).click();
await page.getByText('En marcha').first().waitFor({ timeout: 30000 });

step('serie');
await page.getByRole('button', { name: 'Consola serie' }).click();
await page.getByRole('status').filter({ hasText: 'Conectada' }).waitFor({ timeout: 15000 });
await page.waitForTimeout(15000);
const txt = await page.locator('.xterm-rows').innerText();
console.log('serie texto:', JSON.stringify(txt.slice(0, 120)));
if (!txt.trim()) problems.push('serie: la terminal está vacía');

step('vnc');
await page.getByRole('button', { name: 'Consola gráfica' }).click();
await page.getByRole('status').filter({ hasText: 'Conectada' }).waitFor({ timeout: 15000 });
const canvas = await page.locator('canvas').count();
console.log('canvas:', canvas);
if (!canvas) problems.push('vnc: sin canvas');
await page.screenshot({ path: '/root/pw/vm.png' });

step('tareas, discos, redes, imágenes');
for (const [n, h] of [['Imágenes', 'Imágenes e ISOs'], ['Discos', 'Discos'], ['Redes', 'Redes'], ['Tareas', 'Tareas']]) {
  await page.getByRole('link', { name: n, exact: true }).click();
  await page.getByRole('heading', { name: h, exact: true }).waitFor();
}

step('borrar');
await page.getByRole('link', { name: 'VMs', exact: true }).click();
await page.getByRole('button', { name: 'Forzar apagado' }).click();
await page.getByText('Parada', { exact: true }).waitFor({ timeout: 20000 });
await page.getByRole('button', { name: 'Borrar' }).first().click();
await page.getByRole('dialog').getByRole('textbox').fill('ui-test');
await page.getByRole('dialog').getByRole('button', { name: 'Borrar' }).click();
await page.getByText('No hay máquinas virtuales').waitFor();

step('móvil');
await page.setViewportSize({ width: 375, height: 800 });
await page.goto(base + '/');
await page.getByRole('heading', { name: 'Panel' }).waitFor();
const overflow = await page.evaluate(() => document.documentElement.scrollWidth > innerWidth);
console.log('desborde horizontal en móvil:', overflow);

step('salir');
await page.getByRole('button', { name: 'Salir' }).click();
await page.waitForURL('**/login');

console.log('PROBLEMAS:', JSON.stringify(problems, null, 1));
await browser.close();
process.exit(problems.length ? 1 : 0);
