"""Pack 1–4 trusted visual_preview OBJs into a new local HTML review. Geometry only."""

import argparse
import base64
import json
import math
import os
import sys
from array import array
from pathlib import Path

MAX_BYTES = 192 * 1024 * 1024


def encoded(values):
    if values.itemsize != 4:
        raise ValueError("Expected 32-bit array elements")
    if sys.byteorder != "little":
        values.byteswap()
    return base64.b64encode(values).decode("ascii")


def load(path):
    xyz, indices = array("f"), array("I")
    with path.open(encoding="utf8") as src:
        if not src.readline(256).startswith("# FashionCraft visual preview;"):
            raise ValueError("Expected a visual_preview OBJ")
        for line in src:
            values = line.split()
            if not values or values[0] in ("#", "g", "vt", "s"):
                continue
            if len(values) != 4:
                raise ValueError("Only triangles and XYZ vertices are supported")
            if values[0] == "v":
                point = list(map(float, values[1:]))
                if len(xyz) >= 1_500_000 or not all(
                    math.isfinite(x) and abs(x) <= 100 for x in point
                ):
                    raise ValueError("Invalid or excessive geometry")
                xyz.extend(point)
            elif values[0] == "f":
                face = [int(token.split("/")[0]) - 1 for token in values[1:]]
                if (
                    len(indices) >= 3_000_000
                    or len(set(face)) != 3
                    or not all(0 <= i < len(xyz) // 3 for i in face)
                ):
                    raise ValueError("Invalid triangle or excess faces")
                indices.extend(face)
            else:
                raise ValueError("Unsupported OBJ record")
    if not indices:
        raise ValueError("Empty preview")
    return [encoded(xyz), encoded(indices)]


PAGE = """<!doctype html><html lang="en"><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'">
<meta name="viewport" content="width=device-width,initial-scale=1"><title>FashionCraft · Visual review</title>
<style>body{margin:0;color:#282623;background:#f4f2ee;font:15px system-ui}header,footer{padding:1rem 3vw;display:flex;align-items:center;gap:12px;flex-wrap:wrap}strong{margin-right:auto}button{background:white;border:1px solid #ccc;padding:8px 14px;border-radius:20px;cursor:pointer}canvas{display:block;width:100%;height:72vh;touch-action:none;cursor:grab}footer{color:#655f57;font-size:13px}</style>
<header><strong>FashionCraft · Visual review</strong><span id="switches"></span><button id="front">Front</button><button id="back">Back</button><button id="reset">Reset</button></header>
<canvas aria-label="Drag to orbit, wheel to zoom"></canvas><footer><span id="status">Loading geometry…</span> · Drag to orbit · Scroll to zoom · Geometry only, not a fit check. Contains private garment geometry.</footer>
<script>
'use strict';
const statusLine=document.querySelector('#status'), canvas=document.querySelector('canvas');
try {
const gl=canvas.getContext('webgl2',{antialias:true});if(!gl)throw Error('WebGL 2 unavailable');
function shader(type,source){const s=gl.createShader(type);gl.shaderSource(s,source);gl.compileShader(s);if(!gl.getShaderParameter(s,gl.COMPILE_STATUS))throw Error(gl.getShaderInfoLog(s));return s;}
const program=gl.createProgram();
gl.attachShader(program,shader(gl.VERTEX_SHADER,`#version 300 es
layout(location=0) in vec3 p; uniform vec3 center; uniform vec2 angle; uniform vec3 scale; out vec3 pos;
void main(){vec3 v=p-center;vec2 c=cos(angle),s=sin(angle);
 v.xz=mat2(c.x,-s.x,s.x,c.x)*v.xz; v.yz=mat2(c.y,s.y,-s.y,c.y)*v.yz;
 pos=v;gl_Position=vec4(v*scale,1.);}`));
gl.attachShader(program,shader(gl.FRAGMENT_SHADER,`#version 300 es
precision highp float;in vec3 pos;out vec4 color;
void main(){vec3 n=normalize(cross(dFdx(pos),dFdy(pos)));float k=max(0.,dot(n,normalize(vec3(-.5,.75,.7))));color=vec4(vec3(.33,.48,.58)*(.55+.85*k),1.);}`));
gl.linkProgram(program);if(!gl.getProgramParameter(program,gl.LINK_STATUS))throw Error('Shader link failed');gl.useProgram(program);gl.enable(gl.DEPTH_TEST);gl.clearColor(.957,.949,.933,1);
const uniform=k=>gl.getUniformLocation(program,k), decode=(s,T)=>new T(Uint8Array.from(atob(s),x=>x.charCodeAt(0)).buffer);
const lo=[Infinity,Infinity,Infinity],hi=lo.map(x=>-x);
const variants=__GEOMETRY__.map(([v,f])=>{
 const p=decode(v,Float32Array),t=decode(f,Uint32Array),vao=gl.createVertexArray();gl.bindVertexArray(vao);
 for(let j=0;j<p.length;j++){let i=j%3;lo[i]=Math.min(lo[i],p[j]);hi[i]=Math.max(hi[i],p[j]);}
 for(const [target,data] of [[gl.ARRAY_BUFFER,p],[gl.ELEMENT_ARRAY_BUFFER,t]]){gl.bindBuffer(target,gl.createBuffer());gl.bufferData(target,data,gl.STATIC_DRAW);}
 gl.enableVertexAttribArray(0);gl.vertexAttribPointer(0,3,gl.FLOAT,false,0,0);return {vao,count:t.length};});
const diameter=Math.max(.001,Math.hypot(...hi.map((x,i)=>x-lo[i])));gl.uniform3fv(uniform('center'),hi.map((x,i)=>(x+lo[i])/2));
let yaw=0,tilt=0,zoom=1,current=0;
function draw(){const ratio=Math.min(2,window.devicePixelRatio||1),w=Math.max(1,Math.round(canvas.clientWidth*ratio)),h=Math.max(1,Math.round(canvas.clientHeight*ratio));if(canvas.width!==w||canvas.height!==h){canvas.width=w;canvas.height=h;}
 const scale=1.88*zoom*Math.min(w,h)/diameter;gl.viewport(0,0,w,h);gl.clear(gl.COLOR_BUFFER_BIT|gl.DEPTH_BUFFER_BIT);gl.uniform2f(uniform('angle'),yaw,tilt);gl.uniform3f(uniform('scale'),scale/w,scale/h,-1.9/diameter);
 const v=variants[current]; gl.bindVertexArray(v.vao);gl.drawElements(gl.TRIANGLES,v.count,gl.UNSIGNED_INT,0);if(gl.getError()!==gl.NO_ERROR)throw Error('Rendering failed');statusLine.textContent=`Variant ${current+1} · ${v.count/3} triangles`;}
variants.forEach((v,i)=>{const b=document.createElement('button');b.textContent=String(i+1);b.onclick=()=>{current=i;draw()};document.querySelector('#switches').append(b)});
canvas.onpointerdown=e=>canvas.setPointerCapture(e.pointerId);
canvas.onpointermove=e=>{if(canvas.hasPointerCapture(e.pointerId)){yaw+=e.movementX*.01;tilt+=e.movementY*.01;draw()}};
canvas.onwheel=e=>{e.preventDefault();zoom=Math.max(.3,Math.min(5,zoom*Math.exp(-e.deltaY*.001)));draw()};
document.querySelector('#front').onclick=()=>{yaw=tilt=0;draw()};document.querySelector('#back').onclick=()=>{yaw=Math.PI;tilt=0;draw()};document.querySelector('#reset').onclick=()=>{yaw=tilt=0;zoom=1;draw()};window.onresize=draw;draw();
} catch(e){statusLine.textContent='Preview unavailable: '+e.message;}
</script></html>"""


def pack(paths, out):
    if not 1 <= len(paths) <= 4 or sum(p.stat().st_size for p in paths) > MAX_BYTES:
        raise ValueError("Choose 1–4 visual previews totaling at most 192 MiB")
    if out.suffix.lower() != ".html":
        raise ValueError("Choose a new .html file")
    # Only base64 numeric data goes into the page; no project metadata or panel names.
    data = json.dumps([load(p) for p in paths])
    with open(
        out, "x", encoding="utf8", opener=lambda p, flags: os.open(p, flags, 0o600)
    ) as dst:
        dst.write(PAGE.replace("__GEOMETRY__", data))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("obj", type=Path, nargs="+")
    args = parser.parse_args()
    pack(args.obj, args.out)
