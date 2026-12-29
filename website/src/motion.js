import { animate, inView, scroll, stagger, hover, press } from "motion";

// Motion (powered by Framer Motion) handles page transitions and springs.
// Mascots loop natively with a short resting beat, only while in the viewport.
// Tap or keyboard activation can replay a scene, but hover is never required.
const pref = matchMedia("(prefers-reduced-motion: reduce)");
let paused=pref.matches;
const visible=new Set(),played=new WeakSet(),scenes=new Set(),observers=new Map(),fallbackTimers=new Map(),replayRequests=new Map();
const canPlay=img=>!paused&&!document.hidden&&img.isConnected&&visible.has(img);
const activeSrc=img=>img.dataset.sceneFailed==="true"?img.dataset.sceneFallback||img.dataset.still:img.dataset.scene;
function cancelScene(img){
  clearTimeout(fallbackTimers.get(img));fallbackTimers.delete(img);
  cancelAnimationFrame(replayRequests.get(img));replayRequests.delete(img);
}
function stopScene(img){
  cancelScene(img);
  if(img.dataset.still && img.getAttribute("src")!==img.dataset.still)img.src=img.dataset.still;
}
function playScene(img,{restart=false}={}){
  if(!canPlay(img))return;
  cancelScene(img);
  const src=activeSrc(img);
  if(!src)return;
  const start=()=>{
    replayRequests.delete(img);
    if(!canPlay(img))return;
    img.src=src;
    if(img.dataset.sceneFailed==="true")fallbackTimers.set(img,setTimeout(()=>{
      if(!canPlay(img))return;
      stopScene(img);
      fallbackTimers.set(img,setTimeout(()=>playScene(img),2200));
    },2800));
  };
  if(restart&&img.getAttribute("src")===src){img.src=img.dataset.still;replayRequests.set(img,requestAnimationFrame(start))}else start();
}
function sync(){
  document.documentElement.classList.toggle("motion-paused",paused);
  scenes.forEach(img=>{img.tabIndex=paused?-1:0;img.setAttribute("aria-disabled",String(paused));if(!canPlay(img))stopScene(img);else playScene(img)});
  if(paused)document.querySelectorAll("[data-reveal],[data-stagger] > *, .bar").forEach(el=>{el.style.opacity="1";el.style.transform="none"});
}
pref.addEventListener("change",e=>{paused=e.matches;sync()});
document.addEventListener("visibilitychange",sync);
function wireScenes(){
  for(const img of scenes){if(!img.isConnected){cancelScene(img);observers.get(img)?.();observers.delete(img);visible.delete(img);scenes.delete(img)}}
  document.querySelectorAll("[data-scene]").forEach(img=>{
    if(scenes.has(img))return;
    scenes.add(img);img.setAttribute("role","button");img.tabIndex=paused?-1:0;
    img.setAttribute("aria-label","Replay animation: "+img.alt);img.setAttribute("aria-disabled",String(paused));
    img.addEventListener("error",()=>{if(img.getAttribute("src")===img.dataset.scene&&img.dataset.sceneFallback){img.dataset.sceneFailed="true";playScene(img)}});
    img.addEventListener("click",()=>playScene(img,{restart:true}));
    img.addEventListener("keydown",e=>{if(e.key==="Enter"||e.key===" "){e.preventDefault();playScene(img,{restart:true})}});
    observers.set(img,inView(img,()=>{visible.add(img);playScene(img);return()=>{visible.delete(img);stopScene(img)}},{amount:.3}));
    stopScene(img);
  });
}
wireScenes();
const dynamic=document.getElementById("hero");
if(dynamic)new MutationObserver(wireScenes).observe(dynamic,{childList:true,subtree:true});
document.addEventListener("zia:preview-start",()=>{const mascot=document.getElementById("mascot");if(mascot)playScene(mascot,{restart:true})});
document.addEventListener("zia:preview-done",()=>{if(paused)return;const result=document.getElementById("result"), mascot=document.getElementById("mascot");if(result)animate(result,{opacity:[.3,1],y:[6,0]},{duration:.35,ease:[.22,1,.36,1]});if(mascot)animate(mascot,{scale:[1,1.045,1]},{duration:.5,ease:"easeOut"})});
document.addEventListener("zia:example-change",()=>{if(!paused){const code=document.getElementById("source-code");if(code)animate(code,{opacity:[.4,1],y:[5,0]},{duration:.3,ease:"easeOut"})}});
document.querySelectorAll("[data-reveal]").forEach(el=>inView(el,()=>{if(played.has(el)||paused)return;played.add(el);animate(el,{opacity:[0,1],y:[22,0]},{duration:.62,ease:[.22,1,.36,1]})},{amount:.15}));
document.querySelectorAll("[data-stagger]").forEach(el=>inView(el,()=>{if(played.has(el)||paused)return;played.add(el);animate([...el.children],{opacity:[0,1],y:[17,0]},{duration:.58,delay:stagger(.075),ease:[.22,1,.36,1]})},{amount:.15}));
const graph=document.getElementById("performance-table");
if(graph)inView(graph,()=>{if(paused||played.has(graph))return;played.add(graph);animate([...graph.querySelectorAll(".bar")],{scaleX:[0,1]},{duration:.92,delay:stagger(.048),ease:[.22,1,.36,1]})},{amount:.2});
document.querySelectorAll("[data-spring]").forEach(el=>{
  hover(el,()=>{if(!paused)animate(el,{scale:1.035},{type:"spring",stiffness:420,damping:25});return()=>{if(!paused)animate(el,{scale:1},{type:"spring",stiffness:400,damping:26})}});
  press(el,()=>{if(!paused)animate(el,{scale:.965},{type:"spring",stiffness:500,damping:30});return()=>{if(!paused)animate(el,{scale:1},{type:"spring",stiffness:360,damping:23})}});
});
const progress=document.querySelector(".scroll-progress");
if(progress&&!pref.matches) scroll(animate(progress,{scaleX:[0,1]},{ease:"linear"}));
sync();
