// 设计稿只维护当前页面的演示状态，不写入应用配置。
const sections=['通用','外观','编辑器','图片','高级','插件','Mermaid 图表','正文导出','数学公式','代码语言高亮']
const glyphs=['General','Appearance','Editor','Images','Advanced','Plugins','Mermaid','Export','Math','Highlight']
const families=['GitHub','Notion','Vue','飞书'],ids=['github','notion','vue','feishu']
const modes=['随系统','浅色','暗色','护眼'],systemDark=matchMedia('(prefers-color-scheme: dark)')
const switchNames=['Mermaid 图表','表格增强','正文导出','数学公式','代码语言高亮','图片预览']
const descriptions=['在正文中渲染流程图和时序图。','在单元格中编辑内容，调整行列与对齐。','提供 PDF、Word 和 HTML 导出。','在正文中显示行内公式和公式块。','按代码语言区分关键字、字符串和注释。','显示文档内的图片和只读图片标签。']
const defaults={family:2,style:location.hash==='#dark'?2:1,size:15.5,leading:1.85}
const state={...defaults}
const navItems=[],blocks=[]
const node=(parent,tag,cls='',text='')=>{
 const el=document.createElement(tag);el.className=cls;el.textContent=text;parent.append(el);return el
}
const currentMode=()=>state.style||(systemDark.matches?2:1)
const preview=(i,m)=>'../../../crates/aline-ui/resources/themes/'+ids[i]+'/previews/'+['','light','dark','sepia'][m]+'.png'
function appearance(){
 const m=currentMode(),body=document.body
 body.classList.toggle('dark',m===2);body.classList.toggle('sepia',m===3)
 const accent=[['#0969bd','#73baff','#925523'],['#655e55','#d7c9b5','#86624b'],['#267561','#8bd4bd','#466d53'],['#395fd2','#90abff','#575b9a']][state.family][m-1]
 body.style.setProperty('--accent',accent)
 body.style.setProperty('--tint','color-mix(in srgb,var(--accent) 13%,var(--shell))')
 body.style.setProperty('--size',state.size+'px')
 body.style.setProperty('--leading',state.leading)
 theme.innerHTML=icon(m===2?'sun':'moon')
 document.querySelectorAll('.choices button').forEach((b,i)=>{b.classList.toggle('on',i===state.style);b.setAttribute('aria-pressed',i===state.style)})
 document.querySelectorAll('.sample').forEach((el,i)=>{
  el.classList.toggle('chosen',state.family===i)
  el.querySelector('img').src=preview(i,m)
  el.querySelector('.name').setAttribute('aria-pressed',i===state.family)
 })
}
function cycleMode(){state.style=currentMode()===2?1:2;appearance()}
systemDark.onchange=appearance
function jump(i){panels.scrollTop=blocks[i].offsetTop-blocks[0].offsetTop;track()}
function track(){
 if(prefs.hidden)return
 const top=panels.getBoundingClientRect().top
 let index=0
 blocks.forEach((el,i)=>{if(!el.hidden&&el.getBoundingClientRect().top<=top+12)index=i})
 navItems.forEach((b,i)=>b.classList.toggle('on',i===index))
 groupTitle.textContent=index<6?'应用设置':'插件设置';where.textContent=sections[index]
 const item=navItems[index]
 if(item.offsetTop<anchors.scrollTop||item.offsetTop+item.offsetHeight>anchors.scrollTop+anchors.clientHeight)item.scrollIntoView({block:'nearest'})
}
panels.onscroll=track
function preferences(i){
 pop.hidden=true;document.body.classList.add('config');prefs.hidden=false;jump(i);panels.tabIndex=-1;panels.focus({preventScroll:true})
}
function leave(){prefs.hidden=true;document.body.classList.remove('config');document.querySelector('[data-i=gear]').focus({preventScroll:true})}
function sync(){
 sections.forEach((name,i)=>{
  if(i<6)return
  const disabled=state['plugin'+switchNames.indexOf(name)]===false
  blocks[i].hidden=navItems[i].hidden=disabled
 })
 exportTool.hidden=state.plugin2===false
 document.getElementById('pluginLabel').hidden=blocks.slice(6).every(x=>x.hidden)
 paper.style.whiteSpace=state.wrap===false?'nowrap':'normal'
 raw.style.whiteSpace=state.rawWrap===false?'pre':'pre-wrap'
 paper.querySelectorAll('code').forEach(el=>el.style.whiteSpace=state.codeWrap?'pre-wrap':'pre')
 track()
}
function field(parent,key,title,initial,hint='',choices=null,range=null){
 const row=node(parent,'label','setting row')
 const desc=node(row,'span','',title)
 if(hint)node(desc,'small','',hint)
 const input=node(row,choices?'select':'input')
 input.dataset.key=key;input.setAttribute('aria-label',title)
 if(choices)choices.forEach(t=>input.add(new Option(t,t)))
 else if(typeof initial==='boolean')input.type='checkbox'
 else if(range){input.type='number';[input.min,input.max,input.step]=range;input.required=true}
 else if(key==='color')input.type='color'
 else if(key==='dir'){input.required=true;input.pattern='(?!.*(?:^|/)\\.\\.(?:/|$)).+'}
 defaults[key]=initial;state[key]??=initial
 if(input.type==='checkbox')input.checked=state[key];else input.value=state[key]
 input.oninput=()=>{
  if(!input.checkValidity()){input.reportValidity();return}
  state[key]=input.type==='checkbox'?input.checked:input.type==='number'?input.valueAsNumber:input.value
  if(key==='size'||key==='leading')appearance()
  if(key==='background')row.nextElementSibling.hidden=input.value!=='自定义'
  sync()
 }
 return row
}
function resetSection(i){
 if(i===1){state.family=defaults.family;state.style=defaults.style}
 for(const input of blocks[i].querySelectorAll('[data-key]')){
  const key=input.dataset.key
  if(input.type==='checkbox')input.checked=defaults[key];else input.value=defaults[key]
  input.oninput()
 }
 appearance();sync()
}
sections.forEach((label,i)=>{
 if(i===0||i===6)node(anchors,'small','',i?'插件设置':'应用设置').id=i?'pluginLabel':'appLabel'
 const b=btn(anchors,label,()=>jump(i),glyphs[i]);b.append(label);navItems.push(b)
 const el=node(panels,'div','panel');blocks.push(el)
 const title=node(el,'h2','row',label)
 if(i!==4)btn(title,'重置此分区',()=>resetSection(i),'reset').append('重置')
})
function group(i,title){
 if(title)node(blocks[i],'h3','',title)
 return node(blocks[i],'div','group')
}
const general=group(0)
field(general,'language','界面语言','跟随系统语言','',['跟随系统语言','简体中文','英语'])
field(general,'auto','自动保存',true,'编辑后自动保存已有路径的文档。')
const look=blocks[1],choices=node(look,'div','choices')
modes.forEach((label,i)=>{
 const b=btn(choices,label,()=>{state.style=i;appearance()})
 const mini=node(b,'span','mini')
 mini.style.setProperty('--page',['linear-gradient(115deg,#fafafa 50%,#303335 50%)','#fafafa','#303335','#f3ead5'][i])
 mini.style.setProperty('--stroke',i===2?'#eee':'#606764')
 b.append(label)
})
const typography=group(1,'正文排版')
field(typography,'size','正文字号',15.5,'单位为像素，优先于主题设置。',null,[8,96,.5])
field(typography,'leading','行高倍数',1.85,'',null,[1,3,.05])
const themesTitle=node(look,'h3','row','主题配置')
node(themesTitle,'span','grow')
for(const title of ['导入主题 ZIP','打开主题目录','刷新主题']){
 const b=btn(themesTitle,title,()=>{},title==='刷新主题'?'reset':null)
 if(title!=='刷新主题')b.append(title)
 b.disabled=true;b.title='原生应用功能，设计稿中不可用'
}
const gallery=node(look,'div','gallery')
families.forEach((label,i)=>{
 const sample=node(gallery,'div','sample')
 const thumb=btn(sample,'预览 '+label,()=>previewTheme(i,currentMode()))
 node(thumb,'img').alt=label+' 主题预览'
 const name=btn(sample,'应用 '+label,()=>{state.family=i;appearance()},null,'name')
 name.append(label);node(name,'small','','内置')
 node(sample,'p','',['清晰的蓝色强调与中性的正文配色。','柔和的页面色，适合长文阅读。','绿色强调，正文和代码独立配色。','明快的蓝色强调与偏冷的界面。'][i])
})
const editor=group(2)
field(editor,'wrap','正文自动换行',true)
field(editor,'rawWrap','源码自动换行',true)
field(editor,'codeWrap','代码块自动换行',false)
field(editor,'threshold','大文档阈值',4194304,'超过此大小时以源码模式打开，单位为字节。',null,[0,Number.MAX_SAFE_INTEGER,1])
field(group(3),'dir','图片保存目录','./assets','支持相对路径或绝对路径，不能包含上级目录段。')
const association=node(group(4),'div','setting row')
node(node(association,'span','','Markdown 文件关联'),'small','','在访达中选中 Markdown 文件，打开「显示简介」，在「打开方式」中选择 Aline，再点按「全部更改…」。')
const plugins=group(5)
switchNames.forEach((label,i)=>field(plugins,'plugin'+i,label,true,descriptions[i]))
const diagram=group(6)
field(diagram,'diagramMode','图表主题','跟随应用','',['跟随应用','固定亮色','固定暗色'])
const diagramImport=btn(diagram,'导入图表主题',()=>{});diagramImport.textContent='导入图表主题…';diagramImport.disabled=true;diagramImport.title='原生应用功能，设计稿中不可用'
const pdf=group(7,'PDF')
field(pdf,'page','纸张','A4','',['A4','A3','Letter','Legal'])
field(pdf,'orientation','页面方向','纵向','',['纵向','横向'])
;['上','右','下','左'].forEach((side,i)=>field(pdf,'margin'+i,side+'边距（毫米）',20,'',null,[0,200,.5]))
const word=group(7,'Word (.docx)')
field(word,'word','标题与正文','随文档','',['随文档','紧凑','标准'])
field(word,'wordCode','代码样式','随主题','',['随主题','浅色','暗色','纯文本'])
const htmlOptions=group(7,'HTML')
field(htmlOptions,'styled','保留样式',true)
field(htmlOptions,'copy','复制图片',true,'关闭时保留原始图片引用。')
const math=group(8)
field(math,'background','公式背景','跟随内容主题','',['跟随内容主题','透明','自定义'])
field(math,'color','自定义背景色','#eef5f2').hidden=true
const highlight=group(9)
field(highlight,'highlightStyle','主题系列','跟随应用','',['跟随应用',...families])
field(highlight,'highlightMode','外观模式','跟随应用','',['跟随应用',...modes.slice(1)])
function dialogHeader(title){
 detail.replaceChildren()
 const row=node(detail,'div','row');node(row,'b','grow',title)
 btn(row,'关闭',()=>detail.close(),'close')
 if(!detail.open)detail.showModal()
}
function previewTheme(index,m){
 dialogHeader(families[index]+' · '+modes[m]+'预览')
 const img=node(detail,'img');img.src=preview(index,m);img.alt=families[index]
 const row=node(detail,'div','row')
 const move=step=>previewTheme(index,1+(m+step+2)%3)
 btn(row,'上一模式',()=>move(-1)).append('← 上一模式')
 node(row,'span','grow')
 btn(row,'下一模式',()=>move(1)).append('下一模式 →')
 detail.onkeydown=e=>{if(e.key==='ArrowLeft')move(-1);if(e.key==='ArrowRight')move(1)}
}
for(const [label,k,copy] of [['快捷键一览','keyboard','⌘ ,　打开设置\nEsc　返回编辑器或关闭弹窗\n← →　切换主题预览模式'],['关于 Aline','about','Aline · 原生 Markdown 编辑器\n界面设计预览']]){
 btn(help,label,()=>{dialogHeader(label);detail.onkeydown=null;node(detail,'p','',copy)},k).append(label)
}
document.addEventListener('keydown',e=>{
 if(detail.open)return
 if(e.metaKey&&e.key===','){e.preventDefault();preferences(0)}
 if(e.key==='Escape'&&!prefs.hidden)leave()
})
back.insertAdjacentHTML('afterbegin',icon('right'));appearance();sync()
if(location.hash==='#settings')preferences(0)
if(location.hash==='#appearance')preferences(1)
if(location.hash==='#plugins')preferences(5)
