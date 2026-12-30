-- Optional tools for this playback only. The parent retains settings and IDs.
-- Keep episode text and timing adjustments in memory, scoped to one track.
local utils=require "mp.utils"
local f={lines={}, filtered={}, page=1, query="", rows={}, cursor=1, panel=nil}
local cfg=utils.parse_json(os.getenv("NEN_PLAYER_OPTIONS") or "{}") or {}
local api, primary, ready, replay_to, muted, saved, first, calibration
-- The host resolves these opaque keys in the current player's temp folder.
-- Only request portraits for visible, revealed characters. The bitmap
-- overlays live independently of the ASS panel, including when it closes.
local portrait_dir=os.getenv("NEN_PREVIEWS")
local portraits,slots={},{}
local function portrait(i,key,x,y)
    local old=slots[i]
    if type(key)=="string" and key:match("^%x+$") and portrait_dir then
        if not portraits[key] then
            portraits[key]="pending"
            api.action("portrait:"..key)
        elseif portraits[key]=="ready" then
            x,y=math.floor(x),math.floor(y)
            if not old or old.key~=key or old.x~=x or old.y~=y then
                mp.commandv("overlay-add",40+i,x,y,portrait_dir.."/credit-"..key..".bgra",0,"bgra",38,38,152)
                slots[i]={key=key,x=x,y=y}
            end
            return
        end
    end
    if old then
        mp.commandv("overlay-remove",40+i)
        slots[i]=nil
    end
end
local function clear_portraits(count)
    for i in pairs(slots) do if i>count then portrait(i) end end
end
mp.register_script_message("nen-portrait",function(key)
    if portraits[key]=="pending" then portraits[key]="ready" end
end)
local function tracks() return mp.get_property_native("track-list",{}) end
local function position() return mp.get_property_number("time-pos",0) end
local function track(kind,id)
    for _,t in ipairs(tracks()) do
        if t.type==kind and t.id==id then return t end
    end
end
local function audio()
    local t=track("audio",mp.get_property_number("aid"))
    return t and api.info(t).lang or ""
end
local function request_cast(page)
    -- The host replaces the active song indices and portrait keys per page.
    -- Retire all previous targets before another click can reach them.
    clear_portraits(0)
    portraits={}
    f.people,f.person,f.song,f.song_index=nil,nil,nil,nil
    f.pending_cast=page or 1
    f.cursor,f.page=1,1
    api.action("credits:"..audio()..(page and ":"..page or ""))
end
local function show(text) api.notice(text) end
local function enabled(b) return b and "On" or "Off" end
local function set(prop,value)
    return mp.set_property(prop,tostring(value))
end
local function selected() return mp.get_property("sid","no") end
local function subid() return mp.get_property_number("sid") end
local function text_track(t)
    if not t or t.type~="sub" or api.info(t).kind=="forced" then return false end
    local codec=(t.codec or ""):lower()
    return codec=="subrip" or codec=="webvtt" or codec=="ass" or codec=="ssa" or codec=="mov_text" or codec=="text" or codec=="srt"
end
local function second_available()
    local active=subid()
    if not text_track(track("sub",active)) then return false end
    for _,t in ipairs(tracks()) do
        if t.id~=active and text_track(t) then return true end
    end
    return false
end
-- mpv shares the vertical margin across both subtitle tracks. Keep the user's
-- position, and leave authored signs and image subtitles in place.
local base_margin,margin_key
function f.safe_margin(h,visible)
    if not ready then return end
    if not visible then h=0 end
    if margin_key==h then return end
    margin_key=h
    base_margin=base_margin or mp.get_property_number("sub-margin-y",34)
    local margin=base_margin
    if h>0 and text_track(track("sub",subid())) then
        local pos=mp.get_property_number("sub-pos",100)
        local reserve=math.min(210,math.ceil(106*720/h))
        margin=math.max(margin,reserve-math.floor(math.max(0,100-pos)*7.2))
    end
    if mp.get_property_number("secondary-sid") then
        -- Secondary text is aligned to the bottom of its block. Allow two lines.
        local pos=14+(h>0 and math.min(23,9000/h) or 0)
        mp.set_property_number("secondary-sub-pos",pos)
    end
    if mp.get_property_number("sub-margin-y")~=margin then
        mp.set_property_number("sub-margin-y",margin)
    end
end
local function dialogue(only_sdh)
    local current=track("sub",subid())
    local lang=api.language(cfg.lang) or (current and api.info(current).lang)
    if not lang or lang=="" or lang=="off" then lang=audio() end
    local best,rank=nil,0
    for _,t in ipairs(tracks()) do
        if t.type=="sub" and t.id~=mp.get_property_number("secondary-sid") then
            local info=api.info(t)
            if info.kind~="forced" and (not only_sdh or info.kind=="sdh")
                and (lang=="" or info.lang==lang) then
                local score=1+(t.id==subid() and 3 or 0)+(info.kind=="sdh" and cfg.sdh and 1 or 0)
                if score>rank then rank,best=score,t.id end
            end
        end
    end
    return best
end
local function restore_captions()
    if not saved then return end
    if subid()==saved.temp then
        set("sid",saved.id)
        mp.set_property_native("sub-visibility",saved.visible)
    end
    saved=nil
end
local function temp_captions()
    if not ready then return end
    if muted or replay_to then
        if saved then return end
        local id=dialogue(false)
        if not id then return end
        saved={id=selected(),visible=mp.get_property_native("sub-visibility"),temp=id}
        set("sid",id)
        mp.set_property_native("sub-visibility",true)
    else
        restore_captions()
    end
end
-- The player mute button preserves the old level and sets volume to zero.
-- mpv's own mute property can change independently.
local function update_mute()
    if not ready then return end
    local silent=cfg.on_mute and (mp.get_property_native("mute") or mp.get_property_number("volume",80)<=0)
    if silent~=muted then
        muted=silent
        temp_captions()
    end
end
function f.replay(pos)
    if not cfg.on_replay or not pos or pos<=0 then return end
    replay_to=pos
    f.replay_start=mp.get_time()
    temp_captions()
end
local function pair_choice()
    local lang=audio()
    if lang=="" or not cfg.pair or not cfg.pairs or not cfg.pairs[lang] then return false end
    local choice=cfg.pairs[lang]
    if choice=="off" then set("sid","no");return true end
    if api.restore(choice) then return true end
    show("Saved subtitle track unavailable for "..lang)
    return false
end
local pending_audio
function f.manual(sub,choice)
    if pending_audio then pending_audio:kill();pending_audio=nil end
    if sub then
        saved,replay_to=nil,nil
        mp.set_property_native("sub-visibility",true)
        if choice=="off" then set("secondary-sid","no") end
        local lang=audio()
        if cfg.pair and lang~="" and choice then
            cfg.pairs=cfg.pairs or {}
            cfg.pairs[lang]=choice
            api.action("sub-pair:"..lang..":"..choice)
        end
    else
        pending_audio=mp.add_timeout(.05,function()
            pending_audio=nil
            -- The temporary track must not become the new unmuted choice.
            restore_captions()
            pair_choice()
            temp_captions()
        end)
    end
end
local function night(on)
    if on==f.night then return end
    local ok
    if on then
        ok=mp.commandv("af","add","@nen-night:lavfi=[acompressor=threshold=0.10:ratio=4:attack=6:release=250:makeup=1.8,alimiter=limit=0.92:level=false]")
    else ok=mp.commandv("af","remove","@nen-night") end
    if ok then f.night=on else show("Night mode unavailable for this track") end
end
-- mpv exposes the file's original cue times, before subtitle speed and delay.
local function cue_time(t)
    if t then return math.max(0,t*mp.get_property_number("sub-speed",1)+mp.get_property_number("sub-delay",0)) end
end
-- The hidden overlay redraws slowly. Follow the playhead only while
-- practising, so speed changes and hidden controls cannot skip a cue.
local function pause_on_cue(_,pos)
    if not f.pause_at or not pos or pos<f.pause_at-.08 then return end
    if pos<f.pause_at+.3 and not mp.get_property_native("seeking") then
        mp.set_property_native("pause",true)
    end
    f.pause_at=nil
end
local function practice(on)
    if f.practice then mp.unobserve_property(pause_on_cue) end
    f.practice=on and api.solo
    f.pause_at=f.practice and cue_time(mp.get_property_number("sub-end")) or nil
    if f.practice then mp.observe_property("time-pos","number",pause_on_cue) end
end
local function retime()
    local speed,delay=mp.get_property_number("sub-speed",1),mp.get_property_number("sub-delay",0)
    for _,line in ipairs(f.lines) do line.pos=math.max(0,line.raw*speed+delay) end
    if f.practice then f.pause_at=cue_time(mp.get_property_number("sub-end")) end
    f.refresh=true
end
local function line_changed(_,s)
    if not s or s=="" or not ready or not mp.get_property_native("sub-visibility",true) then return end
    local raw=mp.get_property_number("sub-start")
    if not raw then return end
    local pos=cue_time(raw)
    local text=api.shorten(s:gsub("%s+"," "),320)
    local lines=f.lines
    local index=#lines+1
    while index>1 and lines[index-1].raw>raw+.02 do index=index-1 end
    local prev=lines[index-1]
    if prev and math.abs(prev.raw-raw)<.02 then
        if prev.text==text then return end
        prev.text=text
    else
        table.insert(lines,index,{text=text,pos=pos,raw=raw})
        if #lines>3000 then table.remove(lines,1) end
    end
    f.refresh=true
end
local function reset_timing()
    if calibration then
        mp.set_property_number("sub-speed",calibration.speed)
        mp.set_property_number("sub-delay",calibration.delay)
    end
    calibration,first,f.picked=nil,nil,nil
    retime()
end
function f.install(methods)
    api=methods
    f.night=false
    local function report_tracks()
        if not ready then return end
        local media={audio={},sub={}}
        for _,t in ipairs(tracks()) do
            if media[t.type] and not t.external and #media[t.type]<64 then
                local info=api.info(t)
                if info.lang~="" then table.insert(media[t.type],{lang=info.lang,kind=info.kind}) end
            end
        end
        api.action("track-info:"..utils.format_json(media))
    end
    mp.register_script_message("nen-track-report", report_tracks)
    -- A saved time from a longer source can be past the end of this cut.
    -- Clear it before the initial seek so EOF does not complete an unseen file.
    mp.add_hook("on_preloaded",50,function()
        local length=mp.get_property_number("duration",0)
        if api.solo and length>0 and (cfg.start or 0)>=length then
            mp.set_property("file-local-options/start","0")
            cfg.catchup=false
        end
    end)
    mp.register_event("file-loaded",function()
        ready=true
        if cfg.catchup and api.solo then f.prompt=true end
        if cfg.description then
            local current=audio()
            local found=false
            for _,t in ipairs(tracks()) do
                if t.type=="audio" and current~="" and api.info(t).lang==current and api.info(t).kind=="description" then
                    found=set("aid",t.id)
                    break
                end
            end
            if not found then show("No audio description found for this language") end
        end
        if not pair_choice() and cfg.sdh and cfg.lang~="off" and os.getenv("NEN_SUBTITLE_CHOICE")~="off" then
            local id=dialogue(true)
            if id then set("sid",id) else show("No descriptive captions found for this language") end
        end
        if cfg.night then night(true) end
        muted=nil
        update_mute()
        report_tracks()
    end)
    mp.observe_property("aid","string",function()
        if not ready then return end
        if f.panel=="person" or f.panel=="song" then
            table.remove(f.stack)
            f.panel="cast"
        end
        if f.panel=="cast" then
            request_cast()
        elseif f.people then
            -- Dialogue can be opened from a voice credit. Return to the new cast.
            for i=#(f.stack or {}),1,-1 do
                if f.stack[i].panel=="person" then table.remove(f.stack,i) end
            end
            f.people,f.person=nil,nil
        end
    end)
    mp.observe_property("mute","bool",update_mute)
    mp.observe_property("volume","number",update_mute)
    mp.observe_property("sub-pos","number",function() margin_key=nil end)
    mp.observe_property("secondary-sid","string",function()
        margin_key=nil
        if subid() and mp.get_property_number("secondary-sid")==subid() then
            set("secondary-sid","no")
            mp.set_property_native("sub-visibility",true)
        end
    end)
    mp.observe_property("sid","string",function(_,id)
        if primary==id then return end
        primary=id
        f.lines,f.filtered,f.refresh={}, {},true
        practice(false)
        reset_timing()
        margin_key=nil
        local second=mp.get_property_number("secondary-sid")
        if second and (subid()==second or not text_track(track("sub",subid()))) then
            set("secondary-sid","no")
            mp.set_property_native("sub-visibility",true)
        end
        mp.add_timeout(0,function() if primary==id then line_changed(nil,mp.get_property("sub-text")) end end)
    end)
    mp.observe_property("sub-text","string",line_changed)
    mp.observe_property("sub-speed","number",retime)
    mp.observe_property("sub-delay","number",retime)
    mp.observe_property("sub-end","number",function(_,n)
        if f.practice and api.solo and n then f.pause_at=cue_time(n) end
    end)
    mp.register_event("seek",function()
        f.pause_at=nil
        f.refresh=true
    end)
    mp.register_script_message("nen-phone",function(value) f.phone=value=="on";f.refresh=true end)
    mp.register_script_message("nen-credits",function(data)
        if f.panel~="cast" then return end
        local reply=utils.parse_json(data)
        if not reply or (reply.language and reply.language~=audio()) then return end
        local page=f.pending_cast or (f.people and f.people.page)
        if page and reply.page and reply.page~=page then return end
        f.pending_cast=nil
        for _,person in ipairs(reply.cast or {}) do
            local detail={}
            for part in ((person.note or "").." · "):gmatch("(.-) · ") do
                if part:lower()=="young" or part:lower()=="child" then
                    person.variant=part
                elseif part~="" and part~="Series credit" then
                    detail[#detail+1]=part
                end
            end
            if #detail>0 then person.role_note=table.concat(detail," · ") end
        end
        f.people=reply
        portraits={}
        f.reveal=nil
        f.page,f.cursor=1,1
    end)
    mp.register_script_message("nen-roles",function(actor,data)
        local parent=f.stack and f.stack[#f.stack]
        if (f.panel=="person" or (parent and parent.panel=="person")) and f.person and f.person.actor_id==tonumber(actor) then
            local list=utils.parse_json(data) or {}
            if f.person.loading~=(list.page or 1) then return end
            f.person.other=list.rows or {}
            f.person.page=list.page or 1
            f.person.more,f.person.error=list.more,list.error
            f.person.loading=false
            if f.panel=="person" then f.page,f.cursor=1,1 end
        end
    end)
    mp.register_script_message("nen-loop",function(a,b)
        if not api.solo or not tonumber(a) or not tonumber(b) then return end
        f.loop={tonumber(a)/1000,tonumber(b)/1000}
        mp.set_property_number("ab-loop-a",f.loop[1])
        mp.set_property_number("ab-loop-b",f.loop[2])
        api.action("loop:on")
    end)
    mp.register_script_message("nen-finish",function(value,plans)
        f.finish_text=value~="" and value or nil
        f.plans=utils.parse_json(plans) or {}
    end)
end
function f.tick(now,pos)
    if replay_to and now>f.replay_start+.25 and not mp.get_property_native("seeking") and
        (pos>=replay_to-.05 or now>f.replay_start+90) then
        replay_to=nil
        temp_captions()
    end
    if f.catch_up and now-f.catch_start>.3 and pos>=f.catch_up and not mp.get_property_native("seeking") then
        f.catch_up=nil
        api.action("catchup:end")
    end
end
function f.toggle_night()
    night(not f.night)
    api.action(f.night and "night:on" or "night:off")
end
function f.catchup()
    if f.catch_up or f.loop or not api.solo then return end
    f.catch_up=position()
    f.catch_start=mp.get_time()
    f.prompt=nil
    api.action("catchup:start")
    f.replay(f.catch_up)
    api.jump(math.max(0,f.catch_up-60));api.menu(nil)
end
function f.seek(target)
    local pos=position()
    if api.solo and math.abs(target-pos)>=8 then
        f.return_to,f.return_until=pos,mp.get_time()+6
        api.action("seek-window")
        if target<pos then f.replay(pos) end
    end
    api.jump(target)
end
function f.back()
    if f.return_to then
        local old=f.return_to
        f.return_to,replay_to=nil,nil
        api.action("seek-undone")
        api.jump(old);temp_captions()
    end
end
local function typing(on)
    if (f.typing==true)==on then return end
    f.typing=on
    f.refresh=true
    api.action(on and "typing:on" or "typing:off")
end
local function open(panel)
    typing(false)
    api.menu("tools")
    f.keyboard=api.focus()
    if not f.panel then f.stack={} end
    if f.panel=="choose" and panel=="timing" then
        table.remove(f.stack)
    elseif f.panel and f.panel~=panel then
        table.insert(f.stack,{panel=f.panel,cursor=f.cursor,page=f.page})
    end
    f.panel=panel
    f.cursor,f.page=1,1
    f.refresh=true
    if panel=="stop" then
        f.plans=nil
        f.deadline=math.floor(os.time()/900+4)*900
        api.action("forecast:by"..f.deadline)
    elseif panel=="cast" then
        request_cast()
    elseif panel=="chapters" then
        f.chapters=mp.get_property_native("chapter-list",{})
    end
end
f.open=open
function f.leave()
    clear_portraits(0)
    f.panel=nil
    f.stack=nil
    typing(false)
    f.keyboard=false
    f.preview=nil
    f.reveal=nil
    f.pending_cast=nil
    f.cast_height=nil
    if f.style then f.restore_style() end
end
local function row(title,extra,fn,hot,icon)
    local r={title=title,extra=extra,run=fn,hot=hot,icon=icon}
    f.rows[#f.rows+1]=r
    return r
end
local function page(label,key,note,icon)
    local r=row(label,note,function() open(key) end,false,icon or key)
    r.arrow=true
    return r
end
local function toggle(label,value,fn,icon)
    local r=row(label,enabled(value),fn,false,icon)
    r.toggle=not not value
    return r
end
local function close() api.menu(nil) end
local function clock(t) return api.time(t) end
local function bookmarks(pos)
    if f.loop then
        row("Stop looping",clock(f.loop[1]).." – "..clock(f.loop[2]),function()
            mp.set_property("ab-loop-a","no");mp.set_property("ab-loop-b","no")
            f.loop=nil;api.action("loop:off")
        end,false,"stop_loop")
    elseif f.from then
        row("Loop to here",clock(f.from).." – "..clock(pos),function()
            if pos-f.from<1 then show("Choose an end after the start");return end
            f.loop={f.from,pos}
            mp.set_property_number("ab-loop-a",f.from);mp.set_property_number("ab-loop-b",pos)
            api.action("loop:on")
            api.jump(f.from)
            f.from=nil;close()
        end,false,"loop")
        row("Clear start",nil,function() f.from=nil end,false,"clear")
    else
        row("Set loop start",clock(pos),function() f.from=pos;close();show("Select Loop to here at the end of the scene") end,false,"loop")
    end
    if f.loop and not api.private then
        row("Save loop to moments",nil,function()
            api.action("save-loop:"..f.loop[1]..":"..f.loop[2]);close()
        end,false,"save")
    end
end
local function transcript(pos,calibrate)
    local current=math.floor(pos)
    if f.refresh or current~=f.until_sec or f.query~=f.last_query or f.typing~=f.was_typing or calibrate~=f.calibrating then
        f.filtered={}
        local q=f.query:lower()
        for j=#f.lines,1,-1 do
            local item=f.lines[j]
            if item.pos<=pos+.25 and item.text:lower():find(q,1,true) then
                table.insert(f.filtered,item)
            end
        end
        f.refresh=false
        f.until_sec,f.last_query,f.was_typing,f.calibrating=current,f.query,f.typing,calibrate
    elseif f.transcript then
        f.rows=f.transcript
        return
    end
    f.transcript=f.rows
    row("Search dialogue",f.query,function() typing(true) end).search=true
    if #f.filtered==0 then
        row(#f.lines==0 and "No dialogue yet" or "No matching lines")
        if #f.lines==0 and api.solo then row("Replay last line",nil,api.replay,false,"back") end
    end
    for j=1,#f.filtered do
        local cue=f.filtered[j]
        row(cue.text,clock(cue.pos),function()
            if calibrate then
                f.picked=cue
                open("timing")
            elseif api.solo then
                f.seek(math.max(0,cue.pos-.15));close()
            else show(cue.text) end
        end)
    end
end
local function calibrate()
    page("Choose a line","choose",f.picked and clock(f.picked.pos),"lines")
    if f.picked then
        row(f.picked.text,nil)
        row("Sync to current time",clock(position()),function()
            local t=position()
            local delay=mp.get_property_number("sub-delay",0)
            local speed=mp.get_property_number("sub-speed",1)
            local raw=f.picked.raw
            calibration=calibration or {delay=delay,speed=speed}
            if first then
                if math.abs(t-first.time)<20 then show("Pick two lines at least 20 seconds apart");return end
                if math.abs(raw-first.raw)<.01 then show("Choose a different line");return end
                local rate=(t-first.time)/(raw-first.raw)
                if rate~=rate or rate<.8 or rate>1.2 then show("Check the two lines and try again");return end
                mp.set_property_number("sub-speed",rate)
                mp.set_property_number("sub-delay",first.time-first.raw*rate)
                first=nil
            else
                first={time=t,raw=raw}
                mp.set_property_number("sub-delay",t-raw*speed)
            end
            f.picked=nil
            retime()
            show("Timing adjusted for this track")
        end,false,"timing")
    elseif first then row("Choose a later line to correct drift",nil) end
    if calibration then row("Undo timing changes",nil,reset_timing,false,"back") end
end

-- Share the display units, limits and increments between live changes and style previews.
local subtitle_settings={
    size={title="Size",min=50,max=250,step=5},
    position={title="Vertical position",min=0,max=100,step=1},
    delay={title="Subtitle delay",min=-3600,max=3600,step=.1}
}
function f.subtitle_control(key,raw,apply)
    local spec=subtitle_settings[key]
    local units=key=="size" and raw*100 or key=="position" and 100-raw or raw
    local function set_value(n)
        local actual=key=="size" and n/100 or key=="position" and 100-n or n
        apply(actual,n)
    end
    local factor=key=="delay" and 10 or 1
    local value=math.floor(units*factor+.5)/factor
    local function change(d)
        local n=math.floor((value+(d or 1)*spec.step)*factor+.5)/factor
        n=math.max(spec.min,math.min(spec.max,n))
        if n~=value then set_value(n) end
    end
    local display=key=="delay" and string.format("%.1f s",value) or value.."%"
    return {title=spec.title,extra=display,adjust=true,run=change,key=key,value=value,
        apply=set_value,min=spec.min,max=spec.max,decimals=key=="delay" and 1 or 0}
end

local props={"sub-scale","sub-pos","sub-color","sub-border-color","sub-shadow-offset","sub-ass-override"}
local function apply_style(style)
    for i,name in ipairs(props) do
        if style[i] then set(name,style[i]) end
    end
end
function f.restore_style()
    if not f.style then return end
    apply_style(f.style.old)
    if f.style.resume then mp.set_property_native("pause",false) end
    f.style=nil
end
local function styling()
    if not f.style then
        local old={}
        for i,name in ipairs(props) do old[i]=mp.get_property(name) end
        f.style={old=old,edit={unpack(old)},resume=api.solo and not mp.get_property_native("pause")}
        if f.style.resume then mp.set_property_native("pause",true) end
    end
    local s=f.style
    local edit=s.edit
    local function refresh()
        s.before=false
        edit[6]="force"
        apply_style(edit)
    end
    local function choose(label,n,values,names)
        local color="#"..edit[n]:sub(-6):upper()
        local active=0
        for i,v in ipairs(values) do if v==color then active=i end end
        local r=row(label,names[active] or "Custom",function(direction)
            edit[n]=values[(active-1+(direction or 1))%#values+1];refresh()
        end)
        r.swatch=color:sub(6,7)..color:sub(4,5)..color:sub(2,3)
        r.adjust=true
    end
    for i,key in ipairs({"size","position"}) do
        f.rows[#f.rows+1]=f.subtitle_control(key,tonumber(edit[i]),function(actual)
            edit[i]=actual
            refresh()
        end)
    end
    choose("Text color",3,{"#FFFFFF","#F7E7A1","#CAF0FB","#E0D1FF"},{"White","Yellow","Blue","Lilac"})
    choose("Outline",4,{"#000000","#222633","#563F5B","#FFFFFF"},{"Black","Slate","Plum","White"})
    toggle("Shadow",tonumber(edit[5])~=0,function() edit[5]=tonumber(edit[5])==0 and 2 or 0;refresh() end)
    toggle("Override file style",edit[6]=="force",function()
        edit[6]=edit[6]=="force" and "scale" or "force"
        s.before=false
        apply_style(edit)
    end)
    toggle("Show original",s.before,function()
        s.before=not s.before;apply_style(s.before and s.old or edit)
    end)
    row("Apply",nil,function()
        for i=1,6 do
            if s.old[i]~=edit[i] then
                if i==1 then api.action("sub-adjust:size:"..math.floor(tonumber(edit[i])*100+.5))
                elseif i==2 then api.action("sub-adjust:position:"..(100-tonumber(edit[i])))
                else api.action("sub-style:"..i..":"..edit[i]) end
            end
        end
        s.old=edit
        close()
    end)
    row("Cancel",nil,close)
end
local function people()
    if not f.people then row("Loading credits",nil);return end
    local data=f.people
    if data.message then row(data.message,nil) end
    for index,song in ipairs(data.music or {}) do
        local r=row(song.title,song.artist,function()
            f.song,f.song_index=song,index
            open("song")
        end,false,"music")
        r.kind,r.arrow=song.kind,true
    end
    if not data.message and #(data.cast or {})==0 then row("No voice credits for this audio") end
    if data.page and data.page>1 then row("Previous characters",nil,function() request_cast(data.page-1) end,false,"previous") end
    local last,index=nil,0
    for idx,person in ipairs(data.cast or {}) do
        local key=person.id or idx
        if key~=last then index=index+1 end
        if cfg.spoilers and not (f.reveal or {})[key] then
            if key~=last then
                row("Character "..index,"Reveal",function()
                    f.reveal=f.reveal or {};f.reveal[key]=true
                end,false,"hidden").concealed=true
            end
        else
            local r=row(person.name,person.actor,function()
                -- The previous request may have been replaced by another actor's.
                person.loading=false
                f.person=person;open("person")
            end)
            r.credit,r.arrow=person,true
        end
        last=key
    end
    if data.more and (data.page or 1)<200 then row("More characters",nil,function() request_cast((data.page or 1)+1) end,false,"cast").arrow=true end
end
local function role(pos)
    local p=f.person
    row(p.name,p.actor).credit=p
    if p.personal then
        local text=p.personal
        while #text>0 do
            local lines={}
            for i=1,2 do
                local line=api.fit(text,f.width-72,13)
                if line~=text then
                    line=line:sub(1,-4)
                    local part=line:match("^(.*)%s")
                    if part and #part>#line/2 then line=part end
                end
                if #line==0 then break end
                lines[i]=line
                text=text:sub(#line+1):gsub("^%s+","")
            end
            if not lines[1] then break end
            local r=row(lines[1],lines[2],nil,false,#f.rows==1 and "note" or nil)
            r.personal,r.note=true,true
        end
    end
    local word=p.given and p.given~="" and p.given or p.name:match("^%S+") or p.name
    local match="%f[%w\128-\255]"..word:lower():gsub("(%W)","%%%1").."%f[^%w\128-\255]"
    for i=#f.lines,1,-1 do
        local line=f.lines[i]
        if line.pos<=pos and line.text:lower():find(match) then
            row("Last mention",clock(line.pos),api.solo and function() f.seek(math.max(0,line.pos-.15));close() end or nil,false,"back")
            break
        end
    end
    row("Find earlier dialogue",nil,function()
        f.query=word;open("lines")
    end,false,"search").arrow=true
    if p.actor_id and p.actor_id>0 and not api.private then
        local function request(page)
            p.loading=page
            api.action("roles:"..p.actor_id..":"..page)
        end
        if p.loading then row("Checking roles")
        elseif not p.other then
            row("Other roles in my library",nil,function() request(1) end,false,"cast").arrow=true
        else
            if p.page>1 then row("Previous roles",nil,function() request(p.page-1) end,false,"previous") end
            if p.error then row("Roles unavailable","Retry",function() request(p.page) end)
            elseif #p.other==0 then row("No matching roles on this page") end
            for i,entry in ipairs(p.other) do
                if type(entry)=="table" then
                    row(entry.title,"Reveal role",function() p.other[i]=entry.role.." · "..entry.title end,false,"hidden")
                else
                    local name,anime=entry:match("^(.-) · (.*)$")
                    row(name or entry,anime).note=true
                end
            end
            if p.more then row("More roles",nil,function() request(p.page+1) end,false,"cast").arrow=true end
        end
    end
end
local function theme()
    row(f.song.title,f.song.artist,nil,false,"music").kind=f.song.kind
    row("Search Apple Music",nil,function() api.action("song:"..f.song_index) end,false,"search").external=true
    if f.song.site then
        row("Artist website",nil,function() api.action("artist:"..f.song.artist) end,false,"artist").external=true
    end
end
local function second()
    local id=mp.get_property_number("secondary-sid")
    local active=subid()
    if not text_track(track("sub",active)) then
        row("Select a text dialogue track first")
        if id then row("Turn off second subtitle",nil,function() set("secondary-sid","no") end) end
        return
    end
    row("Off",nil,function()
        set("secondary-sid","no")
        mp.set_property_native("sub-visibility",true)
        practice(false)
    end,not id)
    for _,t in ipairs(tracks()) do
        if t.id~=active and text_track(t) then
            row(api.name(t,true),nil,function()
                set("secondary-sid",t.id)
                mp.set_property_native("secondary-sub-visibility",true)
                margin_key=nil
            end,t.id==id)
        end
    end
    if #f.rows==1 then row("No second text track available") end
    if id then
        local primary_visible=mp.get_property_native("sub-visibility",true)
        toggle("Show primary subtitles",primary_visible,function()
            mp.set_property_native("sub-visibility",not primary_visible)
        end).divider=true
        local visible=mp.get_property_native("secondary-sub-visibility",true)
        toggle("Show second subtitles",visible,function()
            mp.set_property_native("secondary-sub-visibility",not visible)
        end)
    end
    if api.solo then
        toggle("Pause after each line",f.practice,function()
            practice(not f.practice)
        end).divider=not id
    end
end
local function chapters(pos)
    local count=0
    for i,c in ipairs(f.chapters or {}) do
        local t=c.time or 0
        local hidden=cfg.spoilers and t>pos
        local name=(not hidden and c.title and c.title~="") and c.title or "Chapter "..i
        row(name,clock(t),api.solo and function() f.seek(t);close() end or nil,
            t<=pos and (not f.chapters[i+1] or f.chapters[i+1].time>pos))
        count=count+1
        if not hidden then f.rows[count].preview=t end
    end
    if count==0 then row("No chapter markers for this video") end
end
local function tools(pos)
    page("Dialogue","lines")
    if mp.get_property_number("chapters",0)>0 then page("Chapters","chapters") end
    page("Subtitle tools","subtools")
    toggle("Night mode",f.night,f.toggle_night,"night")
    if api.solo then
        if f.catch_up then
            row("Return to where I was",clock(f.catch_up),function() api.jump(f.catch_up);close() end,false,"forward").divider=true
        else
            if not f.loop then row("Catch me up","Last minute",pos>2 and f.catchup or nil,false,"rewind").divider=true end
            page("Loop a scene","loop",f.loop and "On" or nil).divider=f.loop~=nil
        end
    end
    if not api.private then
        if not api.mini() then
            row("Group notes and remote",nil,function() api.action("companion");close() end,false,"phone").divider=true
        end
        if f.phone then row("Disconnect phone",nil,function() api.action("remote-off");close() end,false,"clear") end
    end
    if api.series and not api.private then
        row(f.loop and "Copy loop link" or "Copy link to this moment",nil,function()
            if f.loop then api.action("share:"..f.loop[1]..":"..f.loop[2])
            else api.action("share:"..position()) end
            close()
        end,false,"link").divider=api.mini() and not f.phone
    end
end
local function subtools()
    page("Search dialogue","lines",nil,"search")
    if second_available() then page("Second subtitle","second") end
    if subid() then
        page("Fix timing","timing")
        page("Preview style","style")
    end
    toggle("Captions when muted",cfg.on_mute,function()
        cfg.on_mute=not cfg.on_mute
        update_mute()
        api.action(cfg.on_mute and "caption-mute:on" or "caption-mute:off")
    end,"mute").divider=true
    toggle("Captions on replay",cfg.on_replay,function()
        cfg.on_replay=not cfg.on_replay
        if not cfg.on_replay then replay_to=nil;temp_captions() end
        api.action(cfg.on_replay and "caption-replay:on" or "caption-replay:off")
    end,"back")
    row("Load subtitle file",nil,function() api.action("subtitle");close() end,false,"file").divider=true
end
local function stop()
    if not f.plans then row("Checking runtimes");return end
    local function option(label,key,icon)
        local last=f.plans[key]
        if last or key=="off" then
            row(label,last and "Episode "..last or nil,function() api.action("sleep:"..key);f.finish_text=nil;close() end,false,icon)
        end
    end
    option("End of arc","arc","arc");option("End of season","season","season")
    if f.plans.timed then
        local first=#f.rows+1
        for _,minutes in ipairs({30,60,90,120}) do option("Within "..minutes.." min","fit"..minutes,"stop") end
        if f.rows[first] then f.rows[first].divider=true end
        local earliest=math.floor(os.time()/900+1)*900
        local latest=earliest+95*900
        local function shift(n)
            local target=math.max(earliest,math.min(latest,f.deadline+n*900))
            if target==f.deadline then return end
            f.deadline=target
            api.action("forecast:by"..f.deadline)
        end
        local time=row("Finish by",os.date("%H:%M",f.deadline),function(n) shift(n or 1) end,false,"timing")
        time.value,time.min,time.max=f.deadline,earliest,latest
        time.adjust,time.divider=true,true
        if f.deadline>os.time() then
            local key="by"..f.deadline
            if f.plans[key] then option("Use this time",key,"check")
            elseif f.plans.checked==key then row("This episode ends later")
            else row("Checking finish time") end
        else row("Choose a later time") end
    end
    if #f.rows==0 then row("Finish the queue first") end
    option("Off","off","clear")
    f.rows[#f.rows].divider=true
end
local titles={song="Theme credits",tools="Playback tools",cast="Cast and themes",person="Voice credits",subtools="Subtitle tools",lines="Dialogue",chapters="Chapters",timing="Fix timing",choose="Choose a line",second="Second subtitle",loop="Loop a scene",style="Preview style",stop="Stop at a break"}
local function go_back()
    if f.panel=="style" then f.restore_style() end
    if f.typing then typing(false)
    else
        local previous=table.remove(f.stack)
        if previous then
            f.panel,f.cursor,f.page=previous.panel,previous.cursor,previous.page
            if f.panel=="cast" and not f.people then request_cast() end
            f.refresh=true
        else api.menu(api.parent()) end
    end
end
local function change_page(n)
    f.page=math.min(f.pages,math.max(1,n))
    f.cursor=f.head+(f.page-1)*f.count+1
end
-- Win32 sends text separately from its physical navigation keys. Count
-- whole UTF-8 code points and ignore control characters from editing keys.
function f.type_text(text)
    if not f.typing or (f.panel~="lines" and f.panel~="choose") or type(text)~="string" then return false end
    local count=select(2,f.query:gsub("[^\128-\191]",""))
    local query=f.query
    for c in text:gmatch("[ -~\194-\244][\128-\191]*") do
        if count>=72 then break end
        query=query..c
        count=count+1
    end
    if query==f.query then return false end
    f.query,f.refresh,f.cursor,f.page=query,true,1,1
    return true
end
function f.key(key)
    f.keyboard=true
    if key=="escape" then go_back();return end
    if f.typing then
        if key=="enter" or key=="tab" or key=="backtab" or key=="down" then
            typing(false)
            f.cursor=key=="backtab" and 1 or math.min(2,#f.rows)
            return
        elseif key=="backspace" then f.query=f.query:gsub("[%z\1-\127\194-\244][\128-\191]*$","")
        elseif key=="delete" then f.query=""
        else return end
        f.refresh=true
        f.cursor,f.page=1,1
        return
    end
    if not f.count or #f.rows==0 then return end
    local r=f.rows[f.cursor]
    if key=="backtab" then f.cursor=(f.cursor-2)%#f.rows+1
    elseif key=="up" then f.cursor=math.max(1,f.cursor-1)
    elseif key=="down" or key=="tab" then f.cursor=f.cursor%#f.rows+1
    elseif key=="left" or key=="right" then
        local d=key=="left" and -1 or 1
        if r and r.adjust then r.run(d);return end
        if f.panel=="style" and f.cursor>#f.rows-2 then
            f.cursor=math.max(#f.rows-1,math.min(#f.rows,f.cursor+d))
            return
        end
        change_page(f.page+d);return
    elseif key=="home" then f.cursor=1
    elseif key=="end" then f.cursor=#f.rows
    elseif key=="wheel-up" or key=="wheel-down" or key=="pageup" or key=="pagedown" then change_page(f.page+((key=="wheel-up" or key=="pageup") and -1 or 1));return
    elseif (key=="enter" or key=="pause") and r and r.run then r.run();return end
end
-- Use separate strokes for paths inside another contour. libass can
-- otherwise fill in the whole area, for example the face of a clock.
local icons={
    previous="m 11 4 l 6 9 11 14 6 9 11 4",
    next="m 7 4 l 12 9 7 14 12 9 7 4",
    external="m 4 14 l 14 4 4 14 m 6 4 l 14 4 14 12 14 4 6 4",
    clear="m 4 4 l 14 14 4 4 m 4 14 l 14 4 4 14",
    check="m 2 9 l 7 14 16 4 7 14 2 9",
    cast="m 5 6 b 5 1 13 1 13 6 13 11 5 11 5 6 m 2 16 b 2 8 16 8 16 16 16 8 2 8 2 16",
    lines={"m 2 3 l 16 3 16 13 8 13 4 16 4 13 2 13 2 3","m 5 7 l 13 7 5 7 m 5 10 l 10 10 5 10"},
    chapters="m 6 4 l 16 4 6 4 m 6 9 l 16 9 6 9 m 6 14 l 16 14 6 14 m 2 4 l 3 4 2 4 m 2 9 l 3 9 2 9 m 2 14 l 3 14 2 14",
    subtools={"m 2 3 l 16 3 16 15 2 15 2 3","m 5 8 l 7 8 5 8 m 10 8 l 13 8 10 8 m 5 11 l 10 11 5 11 m 12 11 l 13 11 12 11"},
    night="m 14 12 b 8 13 4 8 6 3 0 5 1 16 9 16 12 16 14 14 15 12 l 14 12",
    rewind="m 8 4 l 2 9 8 14 8 4 m 16 4 l 10 9 16 14 16 4",
    forward="m 2 4 l 8 9 2 14 2 4 m 10 4 l 16 9 10 14 10 4",
    loop="m 2 8 l 2 4 16 4 13 1 16 4 13 7 16 4 2 4 2 8 m 16 10 l 16 14 2 14 5 11 2 14 5 17 2 14 16 14 16 10",
    stop_loop="m 3 3 l 15 3 15 15 3 15 3 3",
    stop={"m 9 2 b 18 2 18 16 9 16 0 16 0 2 9 2","m 9 5 l 9 9 12 11 9 9 9 5"},
    timing={"m 9 4 b 17 4 17 16 9 16 1 16 1 4 9 4 m 7 1 l 11 1 7 1 m 14 6 l 16 4 14 6","m 9 10 l 12 7 9 10"},
    phone={"m 4 1 l 14 1 14 17 4 17 4 1","m 8 14 l 10 14 8 14"},
    link="m 7 6 l 10 3 b 14 0 18 4 15 8 l 12 11 15 8 b 18 4 14 0 10 3 l 7 6 m 6 7 l 3 10 b 0 14 4 18 8 15 l 11 12 8 15 b 4 18 0 14 3 10 l 6 7 m 6 12 l 12 6 6 12",
    save="m 4 2 l 14 2 14 16 9 12 4 16 4 2",
    search="m 8 2 b 16 2 16 14 8 14 0 14 0 2 8 2 m 12 12 l 16 16 12 12",
    back="m 6 3 l 2 7 6 11 2 7 11 7 b 18 7 18 15 11 15 l 8 15 11 15 b 18 15 18 7 11 7 l 2 7 6 3",
    music="m 6 13 l 6 4 15 2 15 11 15 2 6 4 6 13 m 6 13 b 6 9 1 10 1 14 1 17 6 17 6 13 m 15 11 b 15 7 10 8 10 12 10 15 15 15 15 11",
    artist={"m 6 4 b 6 0 12 0 12 4 l 12 8 b 12 12 6 12 6 8 l 6 4","m 3 8 b 3 16 15 16 15 8 15 16 3 16 3 8 m 9 14 l 9 17 9 14"},
    note={"m 3 2 l 15 2 15 11 10 16 3 16 3 2","m 10 16 l 10 11 15 11 10 11 10 16 m 6 6 l 12 6 6 6 m 6 9 l 9 9 6 9"},
    hidden="m 2 2 l 16 16 2 2 m 8 4 b 12 3 15 6 17 9 l 15 12 17 9 b 15 6 12 3 8 4 m 4 6 l 1 9 b 3 12 7 15 11 14 7 15 3 12 1 9 l 4 6",
    second={"m 2 2 l 13 2 13 11 2 11 2 2 m 5 13 l 5 15 16 15 16 6 15 6 16 6 16 15 5 15 5 13","m 5 6 l 10 6 5 6"},
    style="m 3 6 l 3 3 15 3 15 6 15 3 3 3 3 6 m 9 3 l 9 15 9 3 m 6 15 l 12 15 6 15",
    mute="m 2 7 l 5 7 9 3 9 15 5 11 2 11 2 7 m 12 7 l 16 11 12 7 m 16 7 l 12 11 16 7",
    file="m 2 4 l 7 4 9 6 16 6 16 15 2 15 2 4",
    arc={"m 2 4 l 16 4 16 14 2 14 2 4","m 8 7 l 11 9 8 11 8 7"},
    season="m 2 6 l 16 6 16 15 2 15 2 6 m 4 3 l 14 3 4 3",
    controls={"m 2 4 l 16 4 2 4 m 2 9 l 16 9 2 9 m 2 14 l 16 14 2 14","m 6 2 l 6 6 6 2 m 12 7 l 12 11 12 7 m 6 12 l 6 16 6 12"},
    flag="m 3 16 l 3 2 14 2 11 6 14 10 3 10 3 16",
    stats="m 3 10 l 3 15 3 10 m 8 6 l 8 15 8 6 m 13 2 l 13 15 13 2",
}
local function draw_icon(v,key,x,y)
    local path=icons[key]
    if type(path)=="table" then
        for _,stroke in ipairs(path) do v.glyph(x,y,stroke) end
    else v.glyph(x,y,path) end
end
f.draw_icon=draw_icon
local build={tools=tools,lines=function(pos) transcript(pos,false) end,chapters=chapters,cast=people,person=role,
    song=theme,timing=calibrate,choose=function(pos) transcript(pos,true) end,subtools=subtools,second=second,loop=bookmarks,style=styling,stop=stop}
-- Keep the current end of the query visible, including wide characters.
local function query_tail(value,limit)
    local start=#value+1
    while start>1 do
        local i=start-1
        while i>1 and value:byte(i)>=128 and value:byte(i)<192 do i=i-1 end
        limit=limit-(start-i>=3 and 2 or 1)
        if limit<0 then return "…"..value:sub(start) end
        start=i
    end
    return value
end
local ink,muted_ink,rule,hover_color="F2EBEE","D0BDC9","524045","4C353B"
local function over(v,x,y,r,b)
    return v.mx>=x and v.mx<r and v.my>=y and v.my<b
end
local function caption(v,x,y,edge,title,color,strong)
    v.text(x,y,api.fit(title,edge-x,13),13,4,strong and "Segoe UI Semibold" or nil,color or ink,edge)
end
local function search(v,x,y,edge,r,focused)
    local h=v.h<450 and 15 or 17
    v.round(x,y-h,edge,y+h,5,rule)
    v.round(x+1,y-h+1,edge-1,y+h-1,4,"302520")
    draw_icon(v,"search",x+18,y)
    local text=r.title
    if f.query~="" or f.typing then
        local tail=query_tail(f.query,math.floor((edge-x-79)/7.4))
        text=f.typing and tail.."|" or tail
    end
    v.text(x+36,y,text,13,4,nil,(f.query~="" or f.typing) and ink or "B5A4AE",edge-34)
    v.hit(x,y-h,edge,y+h,r.run,false,r.title)
    if f.query~="" then
        if over(v,edge-33,y-h,edge,y+h) then v.round(edge-30,y-12,edge-6,y+12,4,hover_color) end
        draw_icon(v,"clear",edge-18,y)
        v.hit(edge-33,y-h,edge,y+h,function()
            f.query,f.cursor,f.page,f.refresh="",1,1,true
            typing(true)
        end,false,"Clear search")
    end
    if focused then api.announce(r.title.." "..f.query) end
end
local function adjust(v,r,edge,cy)
    local x=edge-148
    local invalid=v.stepper(x,cy,edge,v.h<450 and 14 or 16,r)
    if invalid then r.title=invalid end
    return x-8
end
local function credit(v,r,x,cy,edge)
    local p=r.credit
    local function name(key,left,right,label,note,strong)
        v.photos=v.photos+1
        portrait(v.photos,key,left,cy-19)
        if not slots[v.photos] then
            v.round(left,cy-19,left+38,cy+19,19,rule)
            draw_icon(v,"cast",left+19,cy)
        end
        left=left+48
        local title,second=api.wrap(label,right-left)
        if note then title,second=label,note end
        caption(v,left,cy-(second and 9 or 0),right,title,ink,strong)
        if second then caption(v,left,cy+9,right,second,muted_ink) end
    end
    name(p.portrait,x,v.split-10,r.title,p.variant,true)
    name(p.actor_portrait,v.split+5,edge,r.extra,p.role_note)
end
local function entry(v,r,x,cy,edge)
    if r.arrow or r.external then
        draw_icon(v,r.external and "external" or "next",edge-5,cy)
        edge=edge-21
    end
    if r.credit then
        credit(v,r,x,cy,edge)
        return
    end
    if r.icon then
        draw_icon(v,r.icon,x+8,cy)
        x=x+30
    elseif r.personal then
        x=x+30
    end
    if r.kind then
        v.text(edge,cy,r.kind,13,6,nil,muted_ink)
        edge=edge-68
    end
    if r.kind or r.note then
        local y=cy-((r.extra or r.personal) and 9 or 0)
        caption(v,x,y,edge,r.title,r.personal and muted_ink or ink,r.kind~=nil)
        if r.extra then caption(v,x,cy+9,edge,r.extra,muted_ink) end
        return
    end
    if r.adjust then
        edge=adjust(v,r,edge+3,cy)
    elseif r.toggle~=nil then
        v.switch(r.title,edge,cy,r.toggle)
        edge=edge-43
    elseif r.extra and r.extra~="" then
        local limit=math.floor((edge-x)*.46)
        local note=api.fit(r.extra,limit,13)
        v.text(edge,cy,note,13,6,nil,muted_ink)
        edge=edge-math.min(limit,math.max(26,#note*7.5))-10
    elseif r.hot then
        draw_icon(v,"check",edge-7,cy)
        edge=edge-26
    end
    local color=(r.run or r.hot) and ink or muted_ink
    if (f.panel=="lines" or f.panel=="choose") and v.h>=350 then
        local a,b=api.wrap(r.title,edge-x)
        caption(v,x,cy-(b and 9 or 0),edge,a,color)
        if b then caption(v,x,cy+9,edge,b,color) end
    else
        caption(v,x,cy,edge,r.title,color,r.hot)
    end
end
local function style_actions(v,l,right,bottom)
    local cy=bottom-24
    v.rect(l+15,bottom-46,right-15,bottom-45,rule)
    if f.pages>1 then
        for _,d in ipairs({-1,1}) do
            local cx=l+(d<0 and 26 or 111)
            if f.page+d>=1 and f.page+d<=f.pages then
                if over(v,cx-15,cy-15,cx+15,cy+15) then v.round(cx-15,cy-15,cx+15,cy+15,4,hover_color) end
                draw_icon(v,d<0 and "previous" or "next",cx,cy)
                v.hit(cx-15,cy-15,cx+15,cy+15,function() change_page(f.page+d) end,false,d<0 and "Previous" or "Next")
            end
        end
        v.text(l+69,cy,f.page.." / "..f.pages,13,5,nil,muted_ink)
    end
    for i=#f.rows-1,#f.rows do
        local r=f.rows[i]
        local x=right-91-(#f.rows-i)*83
        local primary=i==#f.rows-1
        local focus=f.keyboard and i==f.cursor
        local hot=focus or over(v,x,cy-16,x+76,cy+16)
        if focus then api.announce(r.title) end
        v.round(x,cy-16,x+76,cy+16,5,primary and (hot and "D4B4CA" or "C8A2B5") or rule)
        if not primary then v.round(x+1,cy-15,x+75,cy+15,4,hot and hover_color or "3F2D30") end
        v.text(x+38,cy,r.title,13,5,"Segoe UI Semibold",primary and "302520" or ink)
        v.hit(x,cy-16,x+76,cy+16,r.run,false,r.title)
    end
end
function f.draw(v)
    local style=f.panel=="style"
    local dialogue=f.panel=="lines" or f.panel=="choose"
    local cast=f.panel=="cast" or f.panel=="person"
    local compact=v.h<450
    local right,bottom=v.right,v.bottom
    if style then bottom=math.min(bottom,450) end
    local width=(cast or dialogue) and 504 or f.panel=="song" and 382 or 322
    local l=math.max(10,right-width)
    f.width=right-l
    f.rows={}
    build[f.panel](v.pos,v.total)
    -- Keep search and the preview actions on screen as result pages change.
    f.head=dialogue and 1 or 0
    local last=#f.rows-(style and 2 or 0)
    local n=last-f.head
    local header=compact and 40 or 48
    local query=dialogue and (compact and 37 or 43) or 0
    local tail=style and 49 or 7
    local pager=style and 0 or compact and 33 or 38
    local step=cast and 48 or (f.panel=="song" or dialogue and v.h>=350) and 43 or (compact and 32 or 37)
    local top_inset=(v.h>=490 and v.w>=640) and 76 or 8
    -- Keep a voice credit and its two actions together at mini player size.
    if cast and compact then header,tail,pager,step,top_inset=34,5,28,43,6 end
    local available=math.min(bottom-top_inset,540)-header-query-tail
    -- Reserve the same space while filtering, so the field stays under the mouse.
    local slots_needed=dialogue and math.max(n,#f.lines,2) or n
    local paged=slots_needed*step>available
    local count=math.max(1,math.floor((available-(paged and pager or 0))/step))
    if not dialogue and n>count then count=math.ceil(n/math.ceil(n/count)) end
    f.count=count
    f.pages=math.max(1,math.ceil(n/count))
    f.cursor=math.max(1,math.min(f.cursor,#f.rows))
    if f.keyboard and f.cursor<=last then f.page=math.ceil((f.cursor-f.head)/count) end
    f.page=math.max(1,math.min(f.page,f.pages))
    local firstrow=f.head+(f.page-1)*count+1
    local lastrow=math.min(firstrow+count-1,last)
    if cast then v.split=math.floor((l+right-21)/2) end
    local top=math.max(6,bottom-header-query-tail-step*math.min(slots_needed,count)-(paged and pager or 0))
    -- Keep the panel under the pointer until the next page arrives.
    if f.panel=="cast" then
        if not f.pending_cast then f.cast_height=bottom-top
        elseif f.cast_height then top=math.max(top_inset,bottom-f.cast_height) end
    end
    if dialogue and f.pages==1 then bottom=top+header+query+tail+step*n end
    v.panel(l,top,bottom)
    local mid=top+math.floor((header-2)/2)
    local side=cast and audio() or f.panel=="stop" and f.finish_text
        or f.panel=="song" and f.song.episodes
    if over(v,l+6,top+4,l+41,top+header-5) then v.round(l+6,top+4,l+41,top+header-5,5,hover_color) end
    v.hit(l+4,top+2,l+45,top+header-3,go_back,false,"Back")
    draw_icon(v,"previous",l+23,mid)
    v.heading(l+44,mid,titles[f.panel])
    if side then v.text(right-17,mid,api.fit(side,f.width-184,13),13,6,nil,muted_ink) end
    v.rect(l+15,top+header-3,right-15,top+header-2,rule)
    local start=top+header
    if f.panel=="cast" and f.pending_cast then
        if f.keyboard then api.announce(f.rows[1].title) end
        v.text((l+right)/2,(start+bottom)/2,f.rows[1].title,13,5,nil,muted_ink)
        v.preview(nil)
        return
    end
    if dialogue then
        search(v,l+12,start+math.floor(query/2),right-12,f.rows[1],f.keyboard and f.cursor==1)
        start=start+query
    end
    v.photos=0
    local preview,center
    for i=firstrow,lastrow do
        local r=f.rows[i]
        local y=start+(i-firstrow)*step
        if i>firstrow and (r.divider or r.credit or r.concealed
            or (not r.kind and f.rows[i-1].kind)) then
            v.rect(l+15,y,right-15,y+1,rule)
        end
        local cy=y+math.floor(step/2)
        local focus=f.keyboard and i==f.cursor
        local hover=over(v,l+7,y,right-7,y+step)
        if focus then
            if r.credit then
                local p=r.credit
                api.announce(r.title..(p.variant and ", "..p.variant or "")..", voiced by "..r.extra
                    ..(p.role_note and ", "..p.role_note or ""))
            else
                api.announce(r.title..(r.extra and " "..r.extra or "")..(r.kind and " "..r.kind or ""))
            end
        end
        if (hover or focus) and r.preview then preview,center=r.preview,cy end
        if r.hot or focus or hover and r.run and not r.adjust then
            v.round(l+7,y+1,right-7,y+step-1,5,r.hot and "594553" or hover_color)
        end
        entry(v,r,l+18,cy,right-18)
        if r.run and not r.adjust then v.hit(l+7,y,right-7,y+step,r.run,false,r.title) end
    end
    clear_portraits(v.photos)
    if f.pages>1 and not style then
        local y=bottom-tail-pager
        if f.page>1 then v.button(l+8,y,l+94,y+pager,"Previous",function() change_page(f.page-1) end,false,true) end
        v.text((l+right)/2,y+pager/2,f.page.." / "..f.pages,13,5,nil,muted_ink)
        if f.page<f.pages then v.button(right-94,y,right-8,y+pager,"Next",function() change_page(f.page+1) end,false,true) end
    end
    if style then style_actions(v,l,right,bottom) end
    if preview and l>220 then
        v.preview(math.floor(preview/5),math.floor(l-205),math.floor(math.min(bottom-112,math.max(top,center-52))))
    else v.preview(nil) end
end
return f
