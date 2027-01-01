import { useEffect, useState } from "react";
import type { BevyStyle } from "bevy-react/jsx";
import { emit, on, type GraphicsState } from "./bevy";

const green = "#68e5a0";
const frame: BevyStyle = {
  width: 720, flexDirection: "column", gap: 7,
  padding: {horizontal: 20, vertical: 12},
  backgroundColor: "rgba(8,14,13,0.96)", border: 1, borderColor: green,
};
const line: BevyStyle = {flexDirection:"row",alignItems:"center",gap:8};
const label: BevyStyle = {width:180,fontSize:15,color:"#d1e4dc"};
const button: BevyStyle = {
  padding:{horizontal:10,vertical:5},border:1,borderColor:"#4c6a5a",
  backgroundColor:"#111d17",minWidth:72,alignItems:"center"
};
const selected: BevyStyle = {...button,borderColor:green,backgroundColor:"#244a36"};
const txt: BevyStyle = {fontSize:15};

type Entry = { value: string; label: string };
function Row({name,field,value,entries,disabled=false}: {
  name:string;field:string;value:string;entries:Entry[];disabled?:boolean
}) {
  return <node style={line}>
    <text style={label}>{name}</text>
    {entries.map(e=><button key={e.value}
      style={e.value===value?selected:button}
      onClick={()=>{if(!disabled)emit("graphics.change",{field,value:e.value});}}>
      <text style={{...txt,color:disabled?"#66736a":e.value===value?green:"#e5ede8"}}>{e.label}</text>
    </button>)}
  </node>;
}
const toggle:Entry[]=[{value:"false",label:"Off"},{value:"true",label:"On"}];
const choose=(value:string,label:string):Entry=>({value,label});
export function Graphics({back}:{back:()=>void}) {
  const [settings,setSettings]=useState<GraphicsState|null>(null);
  useEffect(()=>{
    const off=on("graphics.state",setSettings);
    emit("graphics.change",{field:"menu",value:"open"});
    return ()=>{off();emit("graphics.change",{field:"menu",value:"close"});};
  },[]);
  const val=(v:unknown)=>String(v);
  return <node style={{width:"100%",height:"100%",justifyContent:"center",alignItems:"center",
    backgroundColor:"rgba(4,8,7,0.75)"}}>
    <node style={frame}>
      <node style={{...line,justifyContent:"spaceBetween"}}>
        <text style={{fontSize:26,color:green}}>GRAPHICS / DISPLAY</text>
        <button style={button} onClick={back}><text>Back</text></button>
      </node>
      {settings?<node style={{flexDirection:"column",gap:4}}>
        <Row name="Quality preset" field="preset" value={settings.preset}
          entries={[choose("potato","POTATO"),choose("low","LOW"),choose("medium","MEDIUM"),choose("high","HIGH")]}/>
        <Row name="Display mode" field="fullscreen" value={val(settings.fullscreen)}
          entries={[choose("false","Window"),choose("true","Borderless")]}/>
        <Row name="Window resolution" field="resolution" value={settings.resolution} disabled={settings.fullscreen}
          entries={[choose("960x540","540p"),choose("1280x720","720p"),choose("1600x900","900p"),choose("1920x1080","1080p")]}/>
        <Row name="Vertical sync" field="vsync" value={val(settings.vsync)} entries={toggle}/>
        <Row name="Antialiasing (MSAA)" field="msaa" value={val(settings.msaa)}
          entries={[choose("1","Off"),choose("2","2x"),choose("4","4x")]}/>
        <Row name="Contact shadows (AO)" field="shadows" value={val(settings.shadows)}
          entries={[choose("0","Off"),choose("6","Low"),choose("12","Medium"),choose("18","High")]}/>
        <Row name="Dust particles" field="dust" value={val(settings.dust)}
          entries={[choose("0","Off"),choose("80","Low"),choose("160","Medium"),choose("320","High")]}/>
        <Row name="Lens effects" field="effects" value={val(settings.effects)} entries={toggle}/>
        <Row name="Light shafts" field="shafts" value={val(settings.shafts)} entries={toggle}/>
        <Row name="Portal culling" field="culling" value={val(settings.culling)} entries={toggle}/>
        <Row name="FPS counter" field="fps" value={val(settings.fps)} entries={toggle}/>
        <Row name="Gesture preview" field="gesture_preview" value={val(settings.gesture_preview)} entries={toggle}/>
        <text style={{fontSize:13,color:settings.saved?green:"#ffb35a"}}>
          {settings.saved?"Applied immediately. Preferences are saved locally.":"Applied. Preferences could not be saved."}
        </text>
        <text style={{fontSize:12,color:"#a6b0a9"}}>
          {settings.fullscreen?"Borderless uses the monitor's native resolution.":"Potato removes environment textures and most decorative props. High restores them."}
        </text>
      </node>:<text>Loading settings…</text>}
    </node>
  </node>;
}
