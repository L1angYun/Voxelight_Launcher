import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync, existsSync } from 'node:fs';
import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root=fileURLToPath(new URL('../../', import.meta.url));
const read=(p)=>readFileSync(resolve(root,p),'utf8');
const permissions=()=>JSON.parse(read('src-tauri/capabilities/default.json')).permissions;

/** The Rust file that holds a window command, from the path it is registered with. */
const commandFile=command=>{
   const handlers=read('src-tauri/src/lib.rs').split('generate_handler![')[1].split('])')[0];
   const module=new RegExp(`((?:\\w+::)+)${command}\\b`).exec(handlers)[1].slice(0,-2).replaceAll('::','/');
   return `src-tauri/src/${module}.rs`;
};

test('H03 provides scoped known HTTPS URLs and no raw OS path opener to the renderer',()=>{
   const grants=permissions();
   const open=grants.find(entry=>typeof entry==='object' && entry.identifier==='opener:allow-open-url');
   assert.ok(open, 'known HTTPS URL scopes must be explicit; unscoped command cannot open the device site');
   assert.ok(open.allow.some(({url})=>url==='https://microsoft.com/devicelogin'));
   assert.ok(open.allow.some(({url})=>url==='https://github.com/L1angYun/Voxelight_Launcher'));
   assert.ok(open.allow.some(({url})=>url==='https://www.minecraft.net/store/minecraft-java-bedrock-edition-pc'));
   // The patched lwjgl.dll explanation links its source; get_patched_lwjgl_info builds this URL.
   const repository=/^repository = "([^"]+)"/m.exec(read('src-tauri/Cargo.toml'))[1];
   assert.match(read('src-tauri/src/launch_files.rs'), /env!\("CARGO_PKG_REPOSITORY"\), "\/tree\/main\/third-party\/lwjgl"/);
   assert.ok(open.allow.some(({url})=>url===`${repository}/tree/main/third-party/lwjgl`));
   assert.ok(open.allow.every(({url})=>url.startsWith('https://') && !url.startsWith('https://*')));
   assert.ok(!grants.includes('opener:allow-open-path'));
   assert.match(read('src/features/library/InstanceOverview.tsx'), /command\("open_folder",\s*\{\s*kind:\s*"instance",\s*instanceId: instance\.id/);
});

test('H03 desktop scope covers the real CurseForge Minecraft project routes without a host-wide grant',()=>{
   const opener=permissions().find(entry=>typeof entry==='object' && entry.identifier==='opener:allow-open-url');
   const curseforge=opener.allow.filter(({url})=>/curseforge\.com/i.test(url)).map(({url})=>url);
   assert.deepEqual(curseforge.sort(), [
      'https://www.curseforge.com/minecraft/mc-mods/*',
      'https://www.curseforge.com/minecraft/modpacks/*',
      'https://www.curseforge.com/minecraft/shaders/*',
      'https://www.curseforge.com/minecraft/texture-packs/*',
      'https://www.curseforge.com/projects/*',
   ]);
});

test('H10 every custom command is classified and privileged file access checks a native purpose grant',()=>{
   const file='src-tauri/permissions/launcher.toml';
   assert.ok(existsSync(resolve(root,file)), 'Tauri must enforce a custom command permission manifest for the app');
   const grouped=read(file), capabilities=permissions();
   const allowed=[...grouped.matchAll(/commands\.allow\s*=\s*\[([\s\S]*?)\]/g)]
      .flatMap(([,group])=>[...group.matchAll(/"([a-z0-9_]+)"/g)].map(([,name])=>name));
   const namespaces=[...grouped.matchAll(/^identifier = "(launcher-[a-z-]+)"/gm)].map(([,scope])=>scope);
   assert.ok(namespaces.length>=8 && namespaces.every(scope=>capabilities.includes(scope)));
   const registered=[...read('src-tauri/src/lib.rs').split('generate_handler![')[1].split('])')[0].matchAll(/(?:\w+::)+(\w+)/g)].map(([,name])=>name);
   assert.equal(new Set(allowed).size,allowed.length);
   assert.deepEqual([...allowed].sort(),[...registered].sort());
   assert.ok(!capabilities.includes('dialog:allow-open') && !capabilities.includes('dialog:allow-save'));
   const usage=[['upload_account_skin','Skin'],['set_launcher_background','Background'],['export_launcher_config','PresetWrite'],['import_launcher_config','PresetRead'],['export_instance_zip','InstanceArchive'],['backup_world','WorldWrite'],['import_world','WorldRead'],['import_modpack','PackRead'],['export_modrinth_modpack','PackWrite'],['export_diagnostics','Diagnostics'],['install_optifine_installer','OptifineInstaller']];
   for(const [command,purpose] of usage){
      const source=read(commandFile(command)).split(`fn ${command}(`)[1];
      assert.ok(new RegExp(`grants\\s*\\.\\s*consume\\(\\s*PathUse::${purpose}\\s*,`).test(source?.slice(0,1100) ?? ''), `${command} must consume native ${purpose} authority before work`);
   }
   assert.match(read(commandFile('save_config')),/authorize_changed_config_paths/);
   // Server import: the inspection peeks at the chosen path, the import uses it up.
   const serverImport=read('src-tauri/src/server_import.rs');
   assert.match(serverImport.split('fn inspect_server_import(')[1].slice(0,700),/grants\.peek\(kind\.purpose\(\),/);
   assert.match(serverImport.split('fn import_managed_server(')[1].slice(0,900),/grants\.consume\(request\.kind\.purpose\(\),/);
   assert.match(serverImport,/Self::Jar => PathUse::ServerJar,\s*Self::Folder => PathUse::ServerFolder,/);
   const contentSource=read(commandFile('import_world_datapacks'));
   assert.match(contentSource.split('fn import_world_datapacks(')[1].slice(0,800),/grants\s*\.\s*consume_datapacks\(/);
   const authSource=read('src-tauri/src/auth_commands.rs');
   assert.match(authSource.split('fn read_skin_preview(')[1].slice(0,400),/grants\s*\.\s*peek\(\s*PathUse::Skin\s*,/);
});
