// Exercise the real inline measurement code without network, browser or image fixtures.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import vm from 'node:vm';
const source = fs.readFileSync(new URL('./measure.html',import.meta.url),'utf8').split('<script>')[1].split('</script>')[0];
function fixture(){
  const nodes = new Map();
  function node(){ return {value:'',append(){}, replaceChildren(){}}; }
  function el(id){ if(!nodes.has(id)) nodes.set(id,node()); return nodes.get(id); }
  const noop=()=>{};
  el('view').value='front';
  const board=el('board');
  board.getBoundingClientRect=()=>({left:0,top:0,width:500,height:500});
  board.getContext=()=>({clearRect:noop,drawImage:noop,beginPath:noop,lineTo:noop,fillRect:noop,stroke:noop});
  const scope=vm.createContext({document:{getElementById:el,createElement:node},createImageBitmap:async()=>({width:1000,height:1000,close:noop})});
  vm.runInContext(source,scope);
  const load=()=>el('ref').onchange({target:{files:[{}]}});
  const line=(id,len)=>{el('tool').value=id;el('tool').onchange();for(const clientX of [10,10+len])board.onclick({clientX,clientY:100});};
  return {el,line,load,sheet:()=>JSON.parse(JSON.stringify(vm.runInContext('sheet()',scope)))};
}
test('scaled coordinates, recalibration, no inferred pocket or size',async()=>{
  const {el,load,line,sheet}=fixture(); await load();
  line('flat_chest',250); assert.deepEqual(sheet().targets_cm,{});
  el('known').value='20';line('scale',100);line('flat_chest',250);line('detail',18);
  assert.deepEqual(sheet().targets_cm,{flat_chest:50});
  assert.deepEqual(sheet().views.front.lines.flat_chest.points_px,[[20,200],[520,200]]);
  el('known').value='22';line('scale',100);assert.equal(sheet().targets_cm.flat_chest,55);
});
test('signed zip displacement follows the garment axis and rejects an off-centre hem',async()=>{
  const {el,load,line,sheet}=fixture(); await load();el('known').value='10';line('scale',100);
  function mark(id,a,b){el('tool').value=id;el('tool').onchange();for(const [clientX,clientY] of [a,b])el('board').onclick({clientX,clientY});}
  mark('axis',[220,400],[220,100]);mark('zip',[220,400],[190,140]);assert.equal(sheet().targets_cm.zip_neck_offset,-3);
  mark('zip',[220,400],[245,140]);assert.equal(sheet().targets_cm.zip_neck_offset,2.5);
  mark('axis',[220,400],[40,160]);mark('zip',[220,400],[64,142]);assert.equal(sheet().targets_cm.zip_neck_offset,3);
  mark('zip',[270,400],[64,142]);assert.equal(sheet().conflicts.length,1);assert.equal(sheet().targets_cm.zip_neck_offset,undefined);
});
test('each view has its own scale, conflicting observations cannot be used silently',async()=>{
  const {el,line,load,sheet}=fixture();await load();el('known').value='10';line('scale',100);line('flat_cuff',125);
  el('view').value='back';el('view').onchange();await load();assert.equal(sheet().views.back.cm_per_pixel,null);
  el('known').value='25';line('scale',100);line('flat_cuff',40);
  assert.deepEqual(sheet().targets_cm,{});assert.deepEqual(sheet().conflicts,['flat_cuff']);
});
