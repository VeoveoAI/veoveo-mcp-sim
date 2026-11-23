// Rebuild image-owned native history assets; no runtime fetch or engine in the browser.
import { build } from 'vite';
import react from '@vitejs/plugin-react';
import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import { fileURLToPath } from 'node:url';
const root=path.dirname(fileURLToPath(import.meta.url));
const manifest=JSON.parse(fs.readFileSync(path.join(root,'native-source-hashes.json'),'utf8'));
for(const [name,expected]of Object.entries(manifest.files)){
 const actual=crypto.createHash('sha256').update(fs.readFileSync(path.join(root,'native',name))).digest('hex');
 if(actual!==expected)throw Error(`Native Axionomy source changed: ${name}`);
}
await build({configFile:false,root,plugins:[react()],define:{'process.env.NODE_ENV':JSON.stringify('production')},cacheDir:path.join(root,'.vite-cache'),build:{outDir:path.join(root,'dist'),emptyOutDir:true,minify:true,lib:{entry:path.join(root,'history.tsx'),name:'SimNativeHistory',formats:['iife'],fileName:()=> 'history.js'},rollupOptions:{output:{inlineDynamicImports:true}}}});
const assets=path.resolve(root,'../crates/veoveo-mcp-sim/assets');
const js=fs.readFileSync(path.join(root,'dist/history.js'),'utf8').replaceAll('</script','<\\/script');
if(js.includes('process.env.NODE_ENV'))throw Error('Unreplaced browser process.env');
fs.writeFileSync(path.join(assets,'history.js'),js);
fs.writeFileSync(path.join(assets,'history.css'),'@layer axionomy {\n'+fs.readFileSync(path.join(root,'native/styles.css'),'utf8')+'\n}\n'+fs.readFileSync(path.join(root,'history.css'),'utf8'));
console.log(JSON.stringify({assetBytes:Buffer.byteLength(js),nativeSource:manifest.revision}));
