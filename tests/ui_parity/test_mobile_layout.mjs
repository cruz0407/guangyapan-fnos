// Node 22+ and a local Chrome. No account, API server or npm packages required.
import { spawn } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync, mkdirSync, existsSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { once } from 'node:events';
import { setTimeout as wait } from 'node:timers/promises';
import assert from 'node:assert/strict';

const bin = process.env.CHROME_BIN || ['C:/Program Files/Google/Chrome/Application/chrome.exe', '/usr/bin/google-chrome', '/usr/bin/chromium'].find(p => existsSync(p));
if (!bin) { console.log('Set CHROME_BIN to run mobile layout checks'); process.exit(0); }
const profile = mkdtempSync(join(tmpdir(), 'gyp-layout-'));
const chrome = spawn(bin, ['--headless=new', '--no-first-run', '--disable-background-networking', '--disable-extensions', '--remote-debugging-port=0', `--user-data-dir=${profile}`, 'about:blank'], {stdio:'ignore'});
const screenshots = process.argv.includes('--screenshots');
const report = 'docs/reports/mobile-layout-astra';
const apple = process.argv.find(arg=>/^--apple=(before|after)$/.test(arg))?.split('=')[1];
const quality = apple || process.argv.find(arg=>/^--quality=(before|after)$/.test(arg))?.split('=')[1];
const reviewDir = `docs/reports/${apple ? 'apple-design' : 'ui-quality'}-astra/${quality}`;
const failures = [];
let socket;
try {
  const portFile = join(profile, 'DevToolsActivePort');
  for (let i=0; i<150 && !existsSync(portFile); i++) await wait(100);
  const port = Number(readFileSync(portFile,'utf8').split('\n')[0]);
  const tabs = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
  socket = new WebSocket(tabs.find(t=>t.type==='page').webSocketDebuggerUrl);
  await once(socket, 'open');
  let seq = 0;
  const pending = new Map();
  function send(method, params={}) {
    return new Promise((resolve,reject) => {
      const id=++seq;
      pending.set(id,{resolve,reject});
      socket.send(JSON.stringify({id, method, params}));
    });
  }
  socket.onmessage = ({data}) => {
    const {id,result,error} = JSON.parse(data);
    if (!pending.has(id)) return;
    if (error) pending.get(id).reject(Error(error.message)); else pending.get(id).resolve(result);
    pending.delete(id);
  };
  async function js(expression) {
    const r = await send('Runtime.evaluate',{expression,returnByValue:true,awaitPromise:true});
    if (r.exceptionDetails) throw Error(r.exceptionDetails.exception?.description || r.exceptionDetails.text);
    return r.result.value;
  }
  const root = new URL('../../assets/web/', import.meta.url);
  const source=quality==='before' ? process.env.UI_BASELINE_HTML : new URL('index.html',root);
  if (!source) throw Error('Set UI_BASELINE_HTML to the exported baseline HTML for --quality=before');
  const html = readFileSync(source,'utf8')
    .replace('    bootstrapApp();','    ensureAccessibleFormLabels();')
    .replace(/<script src=.*?<\/script>/,'')
    .replace(/src="\/([^"?]+\.(png|svg))(?:\?[^" ]*)?"/g, (_,name,ext)=>`src="data:image/${ext==='svg'?'svg+xml':ext};base64,${readFileSync(new URL(name==='icon.png'?'icon-256.png':name,root)).toString('base64')}"`);
  await send('Network.enable');
  await send('Network.setBlockedURLs',{urls:['http://*','https://*']});
  // Exercise first paint inside a wide host, not only a later resize.
  await send('Emulation.setTouchEmulationEnabled',{enabled:true,maxTouchPoints:5});
  await send('Emulation.setDeviceMetricsOverride',{width:1280,height:2774,screenWidth:427,screenHeight:925,mobile:true,deviceScaleFactor:3});
  await js(`window.fetch=()=>new Promise(()=>{}); window.setInterval=()=>0; document.write(${JSON.stringify(html)}); document.close()`);
  await js(`
    const blockedFetch=window.fetch;
    window.fetch=async url=>String(url).startsWith('/api/fs/browse?') ? {ok:true,json:async()=>({
      folders:[{name:'旅行相册',path:'/photos'},{name:'archive_'.repeat(8),path:'/archive'}],
      files:[{name:'春日影像集.mp4',path:'/movie.mp4',size:123456789}]
    })} : blockedFetch(url);
    const style=document.createElement('style'); style.textContent='*{transition:none!important;animation:none!important}'; document.head.append(style);
    const sample={fileId:'a',fileName:'春日影像集_2026_1080p.mp4',fileSize:123456789,utime:1760000000,resType:1,fileIndex:1};
    currentRawFiles=[{...sample,fileId:'folder',fileName:'旅行相册',resType:2},sample,{...sample,fileId:'b',fileName:'panorama_'.repeat(10)+'.jpg',fileIndex:2}];
    const sampleFiles=currentRawFiles.slice();
    const fileCard=document.querySelector('#view-files .official-card');
    const moreButton=()=>document.querySelector('#fileTableBody .file-more');
    const visible=e=>!!e?.getClientRects().length;
    quotaText.textContent='18.4 GB / 100 GB';
    currentRawTrash=[sample]; allOfflineTasks=[{...sample,taskId:'1024',totalSize:sample.fileSize,createTime:1760000000,status:2,progress:100}];
    updateOfflineSummary();
    localDownloadsMap.a={...sample,id:'a',status:'downloading',percent:38,speed:'1.2 MB/s',downloaded:'44.74 MB',total:'117.74 MB',eta:'00:01:01'};
    uploadTasksMap.a={...localDownloadsMap.a,status:'uploading',uploadedBytes:46913580};
    dlConfirmPathInput.value='/photos';
    document.querySelector('#dlConfirmItemIcon + div').textContent=sample.fileName;
    allLoadedLogs=[{id:1,time:'12:15:30',category:'system',level:'INFO',message:'服务就绪',details:'媒体库 / 旅行相册'}];
    renderFileList(); renderOfflineTasks(); renderTransfers(); renderUploadTransfers(); renderTrashList(); renderLogs();
    renderCloudFolderTree();
    const nav=[...document.querySelectorAll('.rail-btn')];
    const modals=[...document.querySelectorAll('.modal-backdrop')];
    function inspect(root,phone,logicalWidth) {
      const problems=[];
      const minTarget=43.9*innerWidth/logicalWidth;
      for(const e of [root,...root.querySelectorAll('*:not(svg *)')]) {
        const r=e.getBoundingClientRect(); if(!r.width||!r.height) continue;
        const label=e.id||e.className||e.tagName;
        const css=getComputedStyle(e);
        if(e.matches('.rail-btn') && (r.bottom>innerHeight || r.right>innerWidth || r.top<0 || r.left<0 || !e.contains(document.elementFromPoint(r.x+r.width/2,r.y+r.height/2)))) problems.push(label+':outside');
        if(e.matches('.modal,.official-card,.content-view,#app-container') && (r.left<0||r.right>innerWidth+1||r.bottom>innerHeight+1||r.top<0)) problems.push(label+':bounds');
        if(phone && e.matches('.modal,.official-card') && e.scrollHeight>e.clientHeight+2 && css.overflowY==='hidden') problems.push(label+':clipped');
        // Popovers deliberately extend beyond their trigger, but not beyond the viewport.
        if(e.matches('#accountDropdown,#uploadDropdownMenu') && (r.x<0||r.right>innerWidth||r.bottom>innerHeight)) problems.push(label+':popup');
        if(e.clientWidth && e.scrollWidth>e.clientWidth+2 && !['hidden','clip'].includes(css.overflowX) && !e.matches('input,textarea,select,#userCardBox,.dropdown-wrap')) problems.push(label+'+'+(e.scrollWidth-e.clientWidth));
        if(phone && e.matches('button,select,.rail-btn,[role=tab],.fs-folder-left,.cloud-tree-arrow,.cloud-dest-pill,.cloud-file-row,input:not([type=checkbox],[type=radio],[type=file])') && (r.height<minTarget||r.width<minTarget)) problems.push(label+':'+Math.round(r.width)+'x'+Math.round(r.height));
      }
      return [...new Set(problems)];
    }
  `);
  const viewport = await js(`document.querySelector('meta[name=viewport]').content`);
  const properties = viewport.split(',').map(s=>s.trim());
  for (const token of ['width=device-width','viewport-fit=cover','interactive-widget=resizes-content']) assert(properties.includes(token));
  assert.match(viewport,/initial-scale=1(?:\.0)?(?:,|$)/);
  assert.equal(await js('modals.length'),16);
  assert.doesNotMatch(viewport,/maximum-scale|user-scalable/i);
  const desktopUA = await js('navigator.userAgent');
  const mobileUA = 'Mozilla/5.0 (Linux; Android 14; wv) AppleWebKit/537.36 Version/4.0 Chrome/130.0 Mobile Safari/537.36';
  // The host can assign a desktop-sized layout viewport independently of the handset screen.
  const layout = [[1280,2774,427,925],[980,2120,390,844],[1280,2774,1280,2774,1280/3],
    [1280,592,844,390],[1280,2774,430,932],[1280,900,390,844,1280],
    [320,568],[360,740],[375,812],[390,844],[430,932],[768,1024],[844,390],[1024,768],[1440,900]];
  for (const [width,height,screenWidth=width,screenHeight=height,logicalWidth=screenWidth] of layout) {
    const phone = logicalWidth<1024;
    const dpr = width!==logicalWidth || [320,375,430].includes(width) ? 3 : 1;
    // A handset with a desktop UA must also work when screen metrics are logical.
    const desktopRequest = width===1280 && screenWidth===430;
    const userAgent = (phone && !desktopRequest) || screenWidth===390 ? mobileUA : desktopUA;
    await send('Emulation.setUserAgentOverride',{userAgent});
    await send('Emulation.setTouchEmulationEnabled',{enabled:phone,maxTouchPoints:5});
    await send('Emulation.setDeviceMetricsOverride',{width,height,screenWidth,screenHeight,mobile:phone,deviceScaleFactor:dpr});
    await js(`document.body.dataset.theme='${width===430?'dark':'light'}'; new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(()=>r(true))))`);
    await js('nav[0].click();renderFileList()');
    const state = await js(`(()=>{
      const rail=document.querySelector('#nav-rail').getBoundingClientRect();
      const css=s=>getComputedStyle(document.querySelector(s));
      return {width:innerWidth,screenWidth:screen.width,dpr:devicePixelRatio,wide:document.documentElement.classList.contains('wide-phone'),
        pointer:matchMedia('(pointer:coarse)').matches?'coarse':matchMedia('(pointer:fine)').matches?'fine':'none',
        touches:navigator.maxTouchPoints,bottom:rail.width>=innerWidth-1 && Math.abs(rail.bottom-innerHeight)<1,
        logo:css('.rail-top').display,account:css('#mobileAccountToggle').display,
        cards:css('#fileTableContainer tbody tr').display,columns:[...document.querySelector('.toolbar-left').children].filter(el=>visible(el) && el.getBoundingClientRect().top===uploadDropdownBtn.getBoundingClientRect().top).length,
        buttonHeight:nav[0].getBoundingClientRect().height,
        overflow:document.documentElement.scrollWidth-innerWidth};
    })()`);
    console.log(JSON.stringify(state));
    async function captureHost(name) {
      if (!process.argv.includes('--host-screenshots') || screenWidth!==427) return;
      mkdirSync(report,{recursive:true});
      const shot=await send('Page.captureScreenshot',{format:'png',clip:{x:0,y:0,width,height,scale:1/dpr}});
      writeFileSync(`${report}/fnos-1280-${name}.png`,Buffer.from(shot.data,'base64'));
    }
    await captureHost('files');
    assert.deepEqual([state.width,state.screenWidth,state.dpr,state.touches],[width,screenWidth,dpr,phone?5:0]);
    if (phone) assert.equal(state.pointer, 'coarse');
    else assert(['fine', 'none'].includes(state.pointer), `unexpected desktop pointer media: ${state.pointer}`);
    assert.equal(state.wide, width!==logicalWidth, 'host compensation only on a wide phone');
    if (state.bottom!==phone || (state.logo==='none')!==phone || (state.account!=='none')!==phone ||
        (state.cards==='grid')!==phone || state.overflow>1 || (logicalWidth<=540 && state.columns!==(quality==='before'&&!apple?2:3))) {
      failures.push(`Unexpected shell: ${JSON.stringify(state)}`);
      continue;
    }
    if (phone) assert(Math.abs(state.buttonHeight*logicalWidth/width - (height*logicalWidth/width<=480?44:52))<0.1, 'logical nav size');
    const review = quality && width===logicalWidth && [320,375,430,768,844,1024,1440].includes(width);
    async function check(name,selector) {
      const issues=await js(`inspect(document.querySelector('${selector}'),${phone},${logicalWidth})`);
      if (issues.length) failures.push(`${width} ${name}: ${issues.join(', ')}`);
      if (['transfers','trash','loginModal','pagination','expanded'].includes(name)) await captureHost(name);
      if (review && (apple && [375,1440].includes(width) || ['files','transfers'].includes(name) ||
          [375,430,1440].includes(width) && ['expanded','grid','category','search','upload-menu','account','selected','offline','upload','history','no-tasks','upload-history','upload-empty','strm','logs','trash','settings','loginModal','cloudParsed','cloudAddModal','rename','details','copy','share','receive'].includes(name) ||
          [320,768,844,1024].includes(width) && ['selected','settings','cloudParsed','receive'].includes(name))) {
        const dir=reviewDir;
        mkdirSync(dir,{recursive:true});
        const shot=await send('Page.captureScreenshot',{format:'png',clip:{x:0,y:0,width,height,scale:1/dpr}});
        writeFileSync(`${dir}/${width}-${name}.png`,Buffer.from(shot.data,'base64'));
        if (name==='files' || name==='transfers' || apple && [375,1440].includes(width) && ['grid','settings','share','loginModal','failure','cloudParsed','details'].includes(name)) {
          const theme=await js('document.body.dataset.theme');
          const alternate=theme==='dark'?'light':'dark';
          await js(`document.body.dataset.theme='${alternate}'`);
          const other=await send('Page.captureScreenshot',{format:'png',clip:{x:0,y:0,width,height,scale:1/dpr}});
          writeFileSync(`${dir}/${width}-${name}-${alternate}.png`,Buffer.from(other.data,'base64'));
          await js(`document.body.dataset.theme='${theme}'`);
        }
      }
      const filesShot = process.argv.includes('--file-screenshots') && ({320:['files','pagination','custom'],375:['files','grid','expanded','selected','empty','failure','pagination'],430:['files','pagination']})[width]?.includes(name);
      if (filesShot || screenshots && ({320:['files','loginModal','cloudParsed'],375:['offline','transfers','upload','logs','trash','strm','settings','cloudAddModal'],430:['files','downloadConfirmModal','transfers'],844:['strm','folderPickerModal'],1440:['transfers']})[width]?.includes(name)) {
        mkdirSync(report,{recursive:true});
        const shot=await send('Page.captureScreenshot',{format:'png'});
        writeFileSync(`${report}/${width}-${name}.png`,Buffer.from(shot.data,'base64'));
      }
    }
    if (quality!=='before') {
      assert(await js(`getComputedStyle(document.querySelector('.cat-tab-item.active')).backgroundColor !== getComputedStyle(categoryTabsNav).backgroundColor && getComputedStyle(document.querySelector('.cat-tab-item.active')).boxShadow !== 'none' && getComputedStyle(categoryTabsNav).backgroundColor !== 'rgba(0, 0, 0, 0)'`),'classification segment has a distinct surface');
      if (!phone) assert(await js(`categoryTabsNav.clientWidth <= categoryTabsNav.lastElementChild.getBoundingClientRect().right-categoryTabsNav.getBoundingClientRect().left+6`),'desktop segment hugs its labels');
      if ([320,768,1440].includes(width)) {
        await send('Emulation.setEmulatedMedia',{features:[{name:'prefers-reduced-transparency',value:'reduce'},{name:'prefers-reduced-motion',value:'reduce'}]});
        assert(await js(`getComputedStyle(document.querySelector('#nav-rail')).backdropFilter==='none' && getComputedStyle(document.querySelector('#webAuthModal')).backdropFilter==='none' && getComputedStyle(uploadDropdownBtn).transitionDuration==='0s'`),'reduced effects');
        await send('Emulation.setEmulatedMedia',{features:[]});
        assert(await js(`(()=>{
          const root=document.documentElement, old=root.style.fontSize;
          const name=fileTableBody.rows[2].querySelector('.file-name-text');
          const initial=parseFloat(getComputedStyle(name).fontSize);
          root.style.fontSize='200%';
          const fits=parseFloat(getComputedStyle(name).fontSize)>=initial*1.99 && root.scrollWidth<=innerWidth+1 && name.lastElementChild.getBoundingClientRect().right<=name.getBoundingClientRect().right+1;
          root.style.fontSize=old;
          return fits;
        })()`),'200% file text retains suffix');
      }
      await js(`fileTableBody.querySelector('input').focus({preventScroll:true})`);
      for (const type of ['keyDown','keyUp']) await send('Input.dispatchKeyEvent',{type,key:'Tab',code:'Tab',windowsVirtualKeyCode:9});
      assert(await js(`document.activeElement.matches('button.file-name-cell:focus-visible') && getComputedStyle(document.activeElement).outlineStyle!=='none'`),'visible file focus');
      await js(`document.activeElement.blur();fileCard.scrollTop=fileTableContainer.scrollTop=0`);
      assert(await js(`viewModeListBtn.ariaPressed==='true' && viewModeGridBtn.ariaPressed==='false'`),'list mode announced');
      assert(await js(`Array.from(fileTableBody.rows).every((row,i)=>row.querySelector('input').ariaLabel?.includes(sampleFiles[i].fileName) && row.querySelector('button.file-name-cell')?.ariaLabel?.includes(sampleFiles[i].fileName))`),'named selection and keyboard file actions');
      assert(await js(`fileTableBody.rows[2].querySelector('.file-extension')?.textContent==='.jpg'`),'long file retains extension');
    }
    if (!quality || quality==='after') {
      assert(await js(`getComputedStyle(uploadDropdownBtn).boxShadow==='none' &&
        getComputedStyle(fileSearchInput).borderTopWidth==='0px' &&
        getComputedStyle(document.querySelector('.file-toolbar .btn-secondary')).borderRadius==='8px'`),`flat toolbar ${width}`);
      if (!phone) {
        assert(await js(`getComputedStyle(fileTableBody.querySelector('.actions-cell .btn-secondary')).opacity==='1'`),'actions readable without hover');
        assert(await js(`fileTableBody.rows[1].querySelector('.actions-cell').offsetHeight<=44`),'file actions share one desktop row');
      }
      if (logicalWidth<=430 && height>480) assert(await js(`document.querySelector('.toolbar-left').offsetHeight<=104`),'two rows before selection');
    }
    if(phone) {
      assert(await js(`isLoggedIn=true;mobileAccountToggle.focus();mobileAccountToggle.click();accountDropdown.offsetWidth>0`));
      await check('account','#app-container');
      assert(await js(`mobileAccountToggle.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true}));isLoggedIn=false;accountDropdown.offsetWidth===0`));
    }
    for (const [i,name] of ['files','offline','transfers','strm','logs','trash','settings'].entries()) {
      assert(await js(`nav[${i}].click(); nav[${i}].getAttribute('aria-current')==='page' && document.querySelector('.content-view.active').id==='view-${name}'`));
      if(i===2) await js(`switchTransferType('download');renderTransfers()`);
      await check(name,'#app-container');
      if(i===0) {
        if(phone) {
          assert(await js(`visible(moreButton()) && !visible(filePageSizeCustomInput) && !visible(filePaginationControls)
            && !visible(fileTableBody.querySelector('.col-size')) && !visible(fileTableBody.querySelector('.actions-cell'))
            && fileTableBody.querySelector('.file-meta').textContent.includes('文件夹')
            && fileTableBody.rows[1].querySelector('.file-meta').textContent===formatBytes(sample.fileSize)
            && fileTableBody.rows[0].getBoundingClientRect().height*${logicalWidth}/innerWidth<76`),'compact folder and single-page footer');
          assert(await js(`moreButton().click();moreButton().getAttribute('aria-expanded')==='true' && visible(fileTableBody.querySelector('.actions-cell'))`));
          await check('expanded','#app-container');
          await js(`moreButton().click();fileCard.scrollTop=0`);
        } else assert(await js(`!visible(moreButton()) && visible(filePageSizeCustomInput) && visible(filePaginationControls)`));
        if (review) {
          await js(`switchCategory('video')`); await check('category','#app-container');
          await js(`switchCategory('all');openFileOrganizer('a')`); await check('rename','#fileOrganizer');
          await js(`(async()=>{const saved=window.fetch;
            window.fetch=async()=>({ok:true,json:async()=>({results:[{fileId:'a',state:'completed',fileInfo:sample}]})});
            try {await showOrganizedDetails()} finally {window.fetch=saved}})()`);
          await check('details','#fileOrganizer');
          await js(`closeFileOrganizer();openFileOrganizer('a');chooseCopyTarget()`);
          await js(`cloudTreeData['']=[sampleFiles[0]]; renderCloudFolderTree()`);
          await check('copy','#cloudFolderPickerModal');
          await js(`closeModal('cloudFolderPickerModal');resetFileOrganizer();sharePanel.open(false)`);
          await check('receive','#shareModal'); await js(`closeModal('shareModal')`);
        }
        await js(`uploadDropdownBtn.click()`); await check('upload-menu','#app-container');
        await js(`hideUploadDropdown();applyStrmEnabledState(true);toggleSelectAllTableFiles(true)`); await check('selected','#app-container');
        if(logicalWidth<=540) assert.equal(await js(`getComputedStyle(document.querySelector('.toolbar-left')).gridTemplateColumns.split(' ').length`),2,'batch actions use two columns');
        if(phone) {
          await js(`fileTableBody.rows[1].querySelector('.file-more').click()`);
          assert(await js(`visible(fileTableBody.rows[1].querySelector('.row-strm-btn'))`));
          await check('strm-actions','#app-container');
          await js(`fileTableBody.rows[1].querySelector('.file-more').click()`);
        }
        if (review) {
          await js(`sharePanel.open(true)`); await check('share','#shareModal'); await js(`closeModal('shareModal')`);
        }
        await js(`applyStrmEnabledState(false)`);
        await js(`toggleSelectAllTableFiles(false);setViewMode('grid')`); await check('grid','#app-container');
        if (!quality || quality==='after') assert(await js(`Math.abs(fileGridContainer.children[0].querySelector('[title]').offsetTop-fileGridContainer.children[1].querySelector('[title]').offsetTop)<2`),'grid names share a baseline');
        if (quality!=='before') {
          assert(await js(`viewModeListBtn.ariaPressed==='false' && viewModeGridBtn.ariaPressed==='true'`),'grid mode announced');
          assert(await js(`Array.from(fileGridContainer.children).every((card,i)=>card.querySelector('input').ariaLabel?.includes(sampleFiles[i].fileName) && card.querySelector('button.file-open')?.ariaLabel?.includes(sampleFiles[i].fileName))`),'named grid selection and keyboard actions');
        }
        assert(await js(`fileGridContainer.querySelector('input').click();selectedFileIds.size===1`));
        await js(`toggleSelectAllTableFiles(false);currentRawFiles=[];renderFileList()`);
        assert(await js(`visible(fileTableContainer.querySelector('.empty-container')) && !visible(fileGridContainer)`),'empty grid uses full-width state');
        if (phone) assert(await js(`fileTableContainer.querySelector('.empty-container').offsetWidth >= fileTableContainer.offsetWidth - 16`),'placeholder spans card');
        await check('empty','#app-container');
        await js(`(async()=>{const saved=window.fetch;window.fetch=async()=>({ok:false,json:async()=>({error:'连接中断'})});
          try { await loadFiles('',{reset:true}); } finally { window.fetch=saved; }})()`);
        assert(await js(`visible(fileTableContainer.querySelector('.empty-container button'))`),'retry visible');
        await check('failure','#app-container');
        await js(`currentRawFiles=sampleFiles.slice();setViewMode('list');fileSearchActive=true;syncFileSearchUI();renderFileList()`);
        assert(await js(`!visible(filePaginationBar)`)); await check('search','#app-container');
        await js(`fileSearchActive=false;syncFileSearchUI();currentRawFiles=Array.from({length:43},(_,i)=>({...sample,fileId:'f'+i}));renderFileList();btnNextPage.click()`);
        assert(await js(`currentFilePage===2 && filePageJumpInput.value==='2' && visible(btnNextPage)`));
        await js(`btnLastPage.click();fileCard.scrollTop=fileCard.scrollHeight`);
        assert(await js(`currentFilePage===3 && btnLastPage.disabled && currentPageFiles.length===3`));
        if(phone) assert(await js(`!visible(filePageNumbersContainer) && filePaginationControls.offsetHeight<=48`),'one row of pager controls');
        await check('pagination','#app-container');
        assert(await js(`filePageJumpInput.value=2;filePageJumpInput.dispatchEvent(new Event('change'));currentFilePage===2 && fileCard.scrollTop===0 && fileTableContainer.scrollTop===0`),'jump reveals new page');
        await js(`btnPrevPage.click();filePageSizeSelect.value='custom';filePageSizeSelect.dispatchEvent(new Event('change'));fileCard.scrollTop=fileCard.scrollHeight`);
        assert(await js(`currentFilePage===1 && document.activeElement===filePageSizeCustomInput && visible(filePageSizeCustomInput)`));
        await check('custom','#app-container');
        await js(`syncFilePageSizeInputs(37);renderFileList()`);
        assert(await js(`visible(filePageSizeCustomInput) && filePageSizeCustomInput.value==='37' && getTotalFilePages()===2`));
        await js(`syncFilePageSizeInputs(0);renderFileList()`);
        assert(await js(`currentPageFiles.length===43 && getTotalFilePages()===1`));
        await js(`syncFilePageSizeInputs(20);currentRawFiles=sampleFiles.slice();renderFileList();fileCard.scrollTop=0`);
      }
      if(i===2) {
        if(phone) assert(await js(`getComputedStyle(document.querySelector('.transfer-list-head')).display==='none'`),'mobile transfer cards');
        else assert(await js(`getComputedStyle(document.querySelector('.transfer-list-head')).gridTemplateColumns.split(' ').length===4`),'desktop transfer columns');
        if (review) {
          await js(`switchTransferTab('done')`); await check('no-tasks','#app-container');
          await js(`localDownloadsMap.b={...localDownloadsMap.a,id:'b',status:'completed',percent:100,downloaded:'117.74 MB'};
            localDownloadsMap.c={...localDownloadsMap.a,id:'c',fileName:'panorama.jpg',status:'failed',error:'连接中断'};renderTransfers()`);
          await check('history','#app-container');
          await js(`delete localDownloadsMap.b;delete localDownloadsMap.c;switchTransferTab('active')`);
        }
        await js(`switchTransferType('upload');renderUploadTransfers()`); await check('upload','#app-container');
        if (review) {
          await js(`switchUploadTransferTab('done')`); await check('upload-empty','#app-container');
          await js(`uploadTasksMap.b={...uploadTasksMap.a,id:'b',status:'completed',percent:100,uploadedBytes:sample.fileSize};
            uploadTasksMap.c={...uploadTasksMap.a,id:'c',fileName:'panorama.jpg',status:'failed',error:'连接中断'};renderUploadTransfers()`);
          await check('upload-history','#app-container');
          await js(`delete uploadTasksMap.b;delete uploadTasksMap.c;switchUploadTransferTab('active')`);
        }
      }
      if(i===5) {
        assert(await js(`selectAllTrashCheck.click();!trashBatchRestoreBtn.disabled&&!trashBatchDeleteBtn.disabled`));
        await check('trash-selected','#app-container'); await js(`selectAllTrashCheck.click()`);
      }
    }
    for(const id of await js('modals.map(m=>m.id)')) {
      await js(`nav[6].focus(); openModal('${id}'); cloudAddStep1.style.display='block'; cloudAddStep2.style.display='none'`);
      if(id==='folderPickerModal') await js(`loadFolderPickerList('')`);
      if(id==='nasFilePickerModal') await js(`loadNasFilePickerList('')`);
      if(id==='loginModal') await js(`switchLoginTab('sms')`);
      await check(id,`#${id}`);
      if(id==='uploadModal'||id==='folderUploadModal') {
        const switchTab=id==='uploadModal'?'switchUploadTab':'switchFolderUploadTab';
        await js(`${switchTab}('browser')`); await check(`${id}-browser`,`#${id}`);
        await js(`${switchTab}('nas')`);
      }
      if (id==='loginModal') {
        for (const tab of ['qr','token']) {
          await js(`switchLoginTab('${tab}')`); await check(tab,'#loginModal');
        }
        assert(await js(`(()=>{
          const items=modalFocusableElements(loginModal);
          items.at(-1).focus();
          window.dispatchEvent(new KeyboardEvent('keydown',{key:'Tab',cancelable:true}));
          if(document.activeElement!==items[0]) return false;
          window.dispatchEvent(new KeyboardEvent('keydown',{key:'Tab',shiftKey:true,cancelable:true}));
          return document.activeElement===items.at(-1);
        })()`),'modal keyboard trap');
      }
      if (id==='cloudAddModal') {
        await js(`switchCloudTab('torrent')`); await check('torrent','#cloudAddModal');
        await js(`switchCloudTab('magnet'); showCloudAddStep2({title:'春日影像集',files:currentRawFiles.slice(1),totalSize:123456789});cloudAddSelectAllCb.click()`);
        await check('cloudParsed','#cloudAddModal');
      }
      assert(await js(`closeModal('${id}'); document.activeElement===nav[6]`),`return focus ${id}`);
    }
  }
  // Exercise the same file-list and grid actions with no live credentials or CDN.
  await js(`nav[0].click(); currentRawFiles=[{...sample,fileId:'txt',fileName:'中文.txt'}];
    const malicious='<img src=x onerror=alert(1)><script>oops</script>'+'长'.repeat(2000);
    window.fetch=async (url,init)=>{
      if(url!='/api/files/text') return blockedFetch(url,init);
      const body=JSON.parse(init.body);
      if(init.method!=='POST'||init.cache!=='no-store') throw Error('preview transport');
      return {ok:true,json:async()=>body.remote_id==='txt'?{name:malicious,content:malicious,bytes:6000}:
        {items:[{state:'FAILED',message:'目录或已知二进制格式不支持文本预览'}]}};
    }`);
  for (const width of [320,1440]) {
    await send('Emulation.setDeviceMetricsOverride',{width,height:760,mobile:width===320,deviceScaleFactor:1});
    await wait(100);
    if (quality) {
      await js(`(async()=>{setViewMode('list');renderFileList();const saved=window.fetch;
        const content=allLoadedLogs.map(row=>[row.time,row.level,row.message,row.details].join(' ')).join('\\n');
        window.fetch=async()=>({ok:true,json:async()=>({name:'中文.txt',content,bytes:new TextEncoder().encode(content).length})});
        try {await previewText('txt')} finally {window.fetch=saved}})()`);
      assert(await js('textPreviewDialog.open'));
      const shot=await send('Page.captureScreenshot',{format:'png'});
      writeFileSync(`${reviewDir}/${width}-preview.png`,Buffer.from(shot.data,'base64'));
      await js(`textPreviewDialog.close()`); await wait(50);
    }
    for (const mode of ['list','grid']) {
      assert(await js(`(async()=>{
        setViewMode('${mode}'); renderFileList();
        const root='${mode}'==='grid'?fileGridContainer:fileTableBody;
        const more=root.querySelector('.file-more');
        if(more && visible(more) && more.getAttribute('aria-expanded')==='false') more.click();
        const button=root.querySelector('.preview-text');
        if(!button || !visible(button)) return false;
        button.focus(); button.click(); await new Promise(r=>setTimeout(r,10));
        const dialog=document.getElementById('textPreviewDialog');
        if(!dialog.open || dialog.querySelector('img,script') || dialog.querySelector('pre')?.textContent!==malicious ||
            dialog.scrollWidth>dialog.clientWidth+1 || dialog.offsetWidth>innerWidth) return false;
        dialog.querySelector('button').click(); await new Promise(r=>setTimeout(r,30));
        return !dialog.open && !dialog.textContent.includes(malicious) && document.activeElement===button;
      })()`),`safe preview ${mode} ${width}`);
    }
    assert(await js(`(async()=>{
      toggleSelectAllTableFiles(true);document.querySelector('#fileListStatsText button.preview-text').click();
      await new Promise(r=>setTimeout(r,10)); const dialog=document.getElementById('textPreviewDialog');
      const ok=dialog.open && dialog.textContent.includes('不支持文本预览'); dialog.close(); toggleSelectAllTableFiles(false);return ok;
    })()`),`preview selection ${width}`);
  }
} finally {
  // Windows may keep profile files locked while Chrome's child processes exit.
  // Request a graceful shutdown even when a layout assertion fails.
  if (socket?.readyState === WebSocket.OPEN) {
    socket.send(JSON.stringify({id:0, method:'Browser.close'}));
  }
  socket?.close();
  const stopped = () => chrome.exitCode !== null || chrome.signalCode !== null;
  for (let i=0; i<50 && !stopped(); i++) await wait(100);
  if (!stopped()) {
    const exited = once(chrome,'exit');
    chrome.kill();
    await exited;
  }
  rmSync(profile,{recursive:true,force:true,maxRetries:20,retryDelay:100});
}
if(failures.length) { console.error(failures.join('\n')); process.exitCode=1; }
else console.log('Mobile layout checks passed');
