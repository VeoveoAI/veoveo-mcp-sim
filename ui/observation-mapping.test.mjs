import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import vm from 'node:vm';
const html=fs.readFileSync(new URL('../crates/veoveo-mcp-sim/assets/runs.html',import.meta.url),'utf8');
const code=html.split('/* observation-mapping:start */')[1].split('/* observation-mapping:end */')[0];
// Synthetic native DTOs check literal exchange selection, not economic/physics execution.
function fixture(observation,rates){
 const context=vm.createContext({selected:{document:{physical:{mission:{observations:[observation]}}}}});
 vm.runInContext(code,context);
 const source='fixture/source';
 const history={data:{document:{source:{key:source},frames:rates.map(rate=>({exchange:{rate:{key:source+'/rate/'+rate}}}))}}};
 return context.observationStep(history,observation.sequence);
}
test('ordinary motion selects Rhai verdict even when worker completed but criterion failed',()=>{
 assert.equal(fixture({sequence:1,action:'forward',outcome:'completed',semanticRate:'observe/forward/fail'},['request/forward','observe/forward/fail']),2);
});
test('training selects actual native result and old navigation retains its observation mapping',()=>{
 assert.equal(fixture({sequence:1,action:'train',outcome:'completed',semanticRate:'observe/completed'},['request/train','observe/completed']),2);
 assert.equal(fixture({sequence:1,waypoint:'a',outcome:'arrived'},['request/a','observe/a/arrived']),2);
 assert.equal(fixture({sequence:1,waypoint:'a',outcome:'out_of_bounds'},['request/a','observe/a/adverse/out-of-bounds']),2);
});
