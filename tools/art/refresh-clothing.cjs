
/* Build improved adult-sized hanging clothing using the game's own detailed employee mesh/atlas. */
const fs=require('fs'),path=require('path');
const backup=process.argv[2], root=process.cwd();
const src=n=>path.join(backup,n+'.glb');
const opened=n=>{let b=fs.readFileSync(src(n)),l=b.readUInt32LE(12);return {j:JSON.parse(b.toString('utf8',20,20+l)),b:b.subarray(28+l)}};
function get(o,i){const a=o.j.accessors[i],v=o.j.bufferViews[a.bufferView],n={SCALAR:1,VEC2:2,VEC3:3,VEC4:4}[a.type],sz={5126:4,5125:4,5123:2,5121:1}[a.componentType],read={5126:'readFloatLE',5125:'readUInt32LE',5123:'readUInt16LE',5121:'readUInt8'}[a.componentType];return Array.from({length:a.count},(_,k)=>Array.from({length:n},(_,c)=>o.b[read]((v.byteOffset||0)+(a.byteOffset||0)+k*(v.byteStride||n*sz)+c*sz)))}
function geo(o){const p=o.j.meshes[0].primitives[0];return {p:get(o,p.attributes.POSITION),n:get(o,p.attributes.NORMAL),uv:get(o,p.attributes.TEXCOORD_0),idx:get(o,p.indices).flat()}}
function png(o){const v=o.j.bufferViews[o.j.images[0].bufferView];return o.b.subarray(v.byteOffset,v.byteOffset+v.byteLength)}
function components(g){let a=g.p.map((_,i)=>i),find=i=>a[i]===i?i:a[i]=find(a[i]),join=(i,j)=>a[find(i)]=find(j),known=new Map;g.p.forEach((v,i)=>{const k=v.map(x=>Math.round(x*1e4)).join(',');if(known.has(k))join(i,known.get(k));else known.set(k,i)});for(let i=0;i<g.idx.length;i+=3){join(g.idx[i],g.idx[i+1]);join(g.idx[i],g.idx[i+2])}let m=new Map;g.p.forEach((v,i)=>{let r=find(i),q=m.get(r)||{lo:[9,9,9],hi:[-9,-9,-9]};q.lo=q.lo.map((x,k)=>Math.min(x,v[k]));q.hi=q.hi.map((x,k)=>Math.max(x,v[k]));m.set(r,q)});return i=>m.get(find(i))}
function empty(){return {p:[],n:[],uv:[],idx:[]}}
function copyTriangles(dest,g,which,transform){let map=new Map;for(let t=0;t<g.idx.length;t+=3){let ids=g.idx.slice(t,t+3);if(!which(ids))continue;for(let id of ids){if(!map.has(id)){let [p,n]=transform(g.p[id],g.n[id]);map.set(id,dest.p.length);dest.p.push(p);dest.n.push(n);dest.uv.push(g.uv[id]);}dest.idx.push(map.get(id));}}}
const emp=opened('chr_employee'), eg=geo(emp), badge=p=>Math.abs(p[0])<=.053 && p[1]>=1.287 && p[1]<=1.359 && p[2]>=.137 && p[2]<=.158;
const badgeTri=ids=>ids.every(i=>badge(eg.p[i]));
// Remove the separate front ID badge from the original rig preserving all other skinning/animations.
const iacc=emp.j.accessors[emp.j.meshes[0].primitives[0].indices], bv=emp.j.bufferViews[iacc.bufferView], ni=[];
for(let i=0;i<eg.idx.length;i+=3){let ids=eg.idx.slice(i,i+3);if(!badgeTri(ids))ni.push(...ids);}
let newBin=Buffer.from(emp.b);ni.forEach((i,k)=>newBin.writeUInt16LE(i,(bv.byteOffset||0)+(iacc.byteOffset||0)+k*2));
iacc.count=ni.length;
function glb(file,j,b){let json=Buffer.from(JSON.stringify(j)),pad=Buffer.alloc((4-json.length%4)%4,32),jp=Buffer.concat([json,pad]);let bp=Buffer.concat([b,Buffer.alloc((4-b.length%4)%4)]);let h=Buffer.alloc(20);h.write('glTF');h.writeUInt32LE(2,4);h.writeUInt32LE(28+jp.length+bp.length,8);h.writeUInt32LE(jp.length,12);h.write('JSON',16);let bh=Buffer.alloc(8);bh.writeUInt32LE(bp.length,0);bh.write('BIN\0',4);fs.writeFileSync(file,Buffer.concat([h,jp,bh,bp]));}
glb(path.join(root,'assets/models/chr_employee.glb'),emp.j,newBin);
console.log('badge triangles removed:',(eg.idx.length-ni.length)/3);
function drape(p,n,offset,coat=false){
 let [x,y,z]=p,[nx,ny,nz]=n,side=x<0?-1:1;
 // Blend at the armpit; keep the detailed fabric and seams. Arms hang near the body.
 const influence=Math.max(0,Math.min(1,(Math.abs(x)-.18)/.12));
 const theta=-side*Math.PI*.43*influence,co=Math.cos(theta),si=Math.sin(theta),dx=x-side*.19,dy=y-1.37;
 if(y>1.22 && Math.abs(x)>.18){x=side*.19+dx*co-dy*si;y=1.37+dx*si+dy*co;[nx,ny]=[nx*co-ny*si,nx*si+ny*co]}
 let size=coat?1.12:1.04, yy=coat?(y-.75)*size+.045:(y-.175)*size+.26;
 let X=x*size+offset,Z=z*.82+.015;
 return [[X,yy,Z],[nx,ny,nz]];
}
function addGarment(dst,offset,coat=false){
 copyTriangles(dst,eg,ids=>!badgeTri(ids)&&ids.every(i=>{
  let p=eg.p[i];return p[1]<(coat?1.49:1.49)&&p[1]>(coat?.75:.175)&&Math.abs(p[0])<.696;
 }), (p,n)=>drape(p,n,offset,coat));
}
function addBox(dst,lo,hi){
 for(let f of [[0,1],[0,-1],[1,1],[1,-1],[2,1],[2,-1]]){
 let [axis,sgn]=f, u=(axis+1)%3,v=(axis+2)%3,order=sgn>0?[[0,0],[1,0],[1,1],[0,1]]:[[0,0],[0,1],[1,1],[1,0]],start=dst.p.length,n=[0,0,0];n[axis]=sgn;
 for(const [a,b] of order){let p=lo.slice();p[axis]=sgn>0?hi[axis]:lo[axis];p[u]=a?hi[u]:lo[u];p[v]=b?hi[v]:lo[v];dst.p.push(p);dst.n.push(n);dst.uv.push([.2,.2]);}
 dst.idx.push(start,start+1,start+2,start,start+2,start+3)
 }
}
function staticModel(name, pieces, images){
 const j={asset:{version:'2.0',generator:'Doppely clothing refresh'},scene:0,scenes:[{nodes:[]}],nodes:[],meshes:[],materials:[],images:[],textures:[],bufferViews:[],accessors:[],buffers:[{byteLength:0}]};let chunks=[],size=0;
 const push=b=>{let id=j.bufferViews.length;j.bufferViews.push({buffer:0,byteOffset:size,byteLength:b.length});let pad=Buffer.alloc((4-b.length%4)%4);chunks.push(b,pad);size+=b.length+pad.length;return id;};
 for(let i=0;i<images.length;i++){j.images.push({mimeType:'image/png',bufferView:push(images[i])});j.textures.push({source:i});j.materials.push({name:i?'fabric_suit':'atlas',pbrMetallicRoughness:{baseColorTexture:{index:i},roughnessFactor:i?.85:.78,metallicFactor:i?.03:0}})}
 function accessor(arr,n,type){let flat=arr.flat(),b=Buffer.alloc(flat.length*(type===5126?4:4));flat.forEach((v,i)=>type===5126?b.writeFloatLE(v,i*4):b.writeUInt32LE(v,i*4));let a={bufferView:push(b),componentType:type,count:arr.length,type:n===1?'SCALAR':'VEC'+n};if(n===3&&type===5126){a.min=Array.from({length:n},(_,i)=>arr.reduce((m,p)=>Math.min(m,p[i]),Infinity));a.max=Array.from({length:n},(_,i)=>arr.reduce((m,p)=>Math.max(m,p[i]),-Infinity));}j.accessors.push(a);return j.accessors.length-1}
 pieces.forEach((g,i)=>{let p=accessor(g.p,3,5126),n=accessor(g.n,3,5126),uv=accessor(g.uv,2,5126),idx=accessor(g.idx.map(v=>[v]),1,5125);j.meshes.push({primitives:[{attributes:{POSITION:p,NORMAL:n,TEXCOORD_0:uv},indices:idx,material:i}]});j.nodes.push({name:i?'adult_clothing':name,mesh:i});j.scenes[0].nodes.push(i);console.log(name,i,g.idx.length/3,'triangles',j.accessors[p].min,j.accessors[p].max)});j.buffers[0].byteLength=size;glb(path.join(root,'assets/models',name+'.glb'),j,Buffer.concat(chunks));
}
for(const name of ['fur_suit_rack','wal_coats']){
 let obj=opened(name),g=geo(obj),comp=components(g),frame=empty(),suits=empty();
 if(name==='fur_suit_rack'){
  // Preserve the metal stand, remove the old low-poly helmets and lower the top shelf 4 cm.
  copyTriangles(frame,g,ids=>{let c=comp(ids[0]);return c.hi[0]-c.lo[0]>1.15||c.hi[1]-c.lo[1]>1.4||c.lo[0]<-.65||c.hi[0]>.65},(p,n)=>[p[1]>=1.655&&Math.abs(p[0])<.7?[p[0],p[1]-.04,p[2]]:p,n]);
  addGarment(suits,-.35);addGarment(suits,.35);
  // Same detailed helmet shell, dark visor, respirator and ear parts worn by players.
  for(const x of [-.35,.35]){
   copyTriangles(suits,eg,ids=>ids.every(i=>eg.p[i][1]>=1.49),
       (p,n)=>[[x+p[0]*.95,1.655+(p[1]-1.49)*(.295/.31),p[2]*.95],n]);
  }
  // Preserve the full original stand envelope for its collider, including the feet and upper shelf.
  addBox(frame,[-.7,0,-.275],[-.65,.045,.275]);addBox(frame,[.65,0,-.275],[.7,.045,.275]);
 }else{
  copyTriangles(frame,g,ids=>{let c=comp(ids[0]);return c.hi[0]-c.lo[0]>.9},(p,n)=>[p,n]);
  addGarment(suits,0,true);
 }
 staticModel(name,[frame,suits],[png(obj),png(emp)]);
}
