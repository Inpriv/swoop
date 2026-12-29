// Renders tests/fit.html at two scales for fit.py. Needs playwright-core and Chrome.
import {chromium} from 'playwright-core';import fs from 'fs';
const b=await chromium.launch({executablePath:'/usr/bin/google-chrome'});for(const s of [1,2]){const p=await b.newPage({viewport:{width:1920,height:1080},deviceScaleFactor:s});await p.goto(new URL('fit.html',import.meta.url).href);await p.waitForTimeout(200);await p.screenshot({path:`/tmp/fit${s}.png`});if(s==1)fs.writeFileSync('/tmp/fit.json',JSON.stringify(await p.evaluate('things()')))}await b.close()
