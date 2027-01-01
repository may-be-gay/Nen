local assdraw = require "mp.assdraw"
local options = {series="false", skip_intros="false", skip_outros="false", skip_recaps="false", together="false", private="false", next="false", speed_slider="true", seek_seconds=5}
require("mp.options").read_options(options, "nen")
local overlay = mp.create_osd_overlay("ass-events")
local activity = mp.get_time()
local reduced_motion=os.getenv("NEN_REDUCED_MOTION")=="1"
local buttons, menu, drag = {}, nil, nil
-- The room starts paused. Keep shared controls locked until the server grants them.
local can_control,can_pause=options.together~="true",options.together~="true"
local preview_speed
local solo=options.together~="true"
local session={positions={},index=1,nav={},clock=0,sleep="off",lines={}}
local speed_presets={.5,1,1.25,1.5,2,3,4}
local message,until_time,context_x,context_y="",0,0,0
local context_index,context_focus=1,false
local action_icons={
    screenshot={"m 1 5 l 5 5 7 2 11 2 13 5 17 5 17 15 1 15 1 5","m 9 7 b 13 7 13 13 9 13 5 13 5 7 9 7"},
    ["copy-screenshot"]={"m 6 6 l 16 6 16 16 6 16 6 6","m 4 12 l 2 12 2 2 12 2 12 4 12 2 2 2 2 12 4 12"},
    download={"m 2 12 l 2 16 16 16 16 12 16 16 2 16 2 12 m 9 2 l 9 11 5 7 9 11 13 7 9 11 9 2"}
}
local context_actions={{"Save screenshot","screenshot"},{"Copy screenshot","copy-screenshot"}}
local can_download=options.series=="true"
local torrent=can_download and os.getenv("NEN_EDIT")~="1"
if can_download then table.insert(context_actions,{"Download video","download"}) end
mp.register_script_message("nen-notice",function(value)
    message=value
    activity=mp.get_time()
    until_time=activity+2.8
end)
local stats, scroll = nil, 0
mp.register_script_message("nen-stats",function(data)
    if menu=="details" then stats=require("mp.utils").parse_json(data) end
end)
local preview_time = nil
local pointer_x, pointer_y = -1, -1

local function action(name)
    if name=="download" then
        local info={height=mp.get_property_number("height",0),audio={},sub={}}
        for _,track in ipairs(mp.get_property_native("track-list",{})) do
            local group=info[track.type]
            if type(group)=="table" and not track.external then
                table.insert(group,{lang=track.lang or "",name=track.title or ""})
            end
        end
        name="download:"..require("mp.utils").format_json(info)
    end
    mp.commandv("script-message", "nen-control", name)
end
function session.set_cursor(mode)
    if session.cursor==mode then return end
    session.cursor=mode
    action(mode)
end
mp.register_script_message("nen-session",function(sleep,seconds,clock,available)
    session.clock=tonumber(clock) or 0
    if not solo then return end
    options.next=available
    session.sleep=sleep
    session.deadline=mp.get_time()+(tonumber(seconds) or 0)
end)

local has_episodes=os.getenv("NEN_HAS_EPISODES")=="1"
local personal=solo and options.private~="true"
local can_report=torrent and options.together~="true" and options.private~="true"
local mini,pinned=false,false
local preview_dir, mpv = os.getenv("NEN_PREVIEWS"), os.getenv("NEN_PLAYER_PATH")
local tools=dofile(preview_dir.."/panels.lua")
local episodes,jump_digits,visible_rows=nil,"",1
local stills={}
local function episode_still(i,key,x,y)
    -- Overlay 1 belongs to the scrubber. Each visible row has its own slot.
    local previous=stills[i]
    if preview_dir and type(key)=="string" and key:match("^%x+$") then
        if not previous or previous.key~=key or previous.x~=x or previous.y~=y then
            mp.commandv("overlay-add",10+i,x,y,preview_dir.."/ep-"..key..".bgra",0,"bgra",80,45,320)
            stills[i]={key=key,x=x,y=y}
        end
    elseif previous then
        mp.commandv("overlay-remove",10+i)
        stills[i]=nil
    end
end
local function clear_stills(count)
    for i in pairs(stills) do if i>count then episode_still(i) end end
end
local function request_episodes(first)
    action("episodes:"..first..":"..visible_rows)
end
mp.register_script_message("nen-episodes",function(data)
    if menu~="episodes" then return end
    local page=require("mp.utils").parse_json(data)
    if not page or (page.queue==true)~=(session.queue==true) then return end
    local previous=episodes
    local old_row=session.row
    episodes=page
    local start=page.start
    local last=start+math.min(visible_rows,#page.rows)-1
    local desired=session.wanted
    if desired and desired>=start and desired<=last then session.wanted=nil else desired=nil end
    session.row=math.max(start,math.min(last,desired or session.row or page.current or start))
    -- Labels and thumbnails arrive after the first draw. Keep the action
    -- selected while its row is unchanged, even when the user tabs to Add.
    local item=page.rows[session.row-start+1]
    if session.row~=old_row or not item or not previous or previous.revision~=page.revision
        or session.col=="add" and (not page.add or item[4] or item[3]=="Playing" or item[3]=="Upcoming") then
        session.col=0
    end
end)
local numeric
local function change_menu(next_menu)
    session.pan=nil
    if menu=="episodes" and next_menu~="episodes" then
        clear_stills(0)
        action("episodes-closed")
    end
    if menu=="tools" and next_menu~="tools" then tools.leave() end
    if (menu==nil)~=(next_menu==nil) then action(next_menu and "panel:open" or "panel:closed") end
    if menu~=next_menu then
        if menu=="more" or menu=="sub" then session.parent=menu end
        if not menu and next_menu then session.toolbar=session.focus end
        if menu and not next_menu then
            session.parent=nil
            session.focus=session.focus and session.toolbar or false
            if not session.focus then session.announce(nil) end
        end
        if session.focus then
            session.positions[menu or "bar"]=session.index
            session.index=session.positions[next_menu or "bar"] or 1
        else
            session.index=1
        end
    end
    numeric=nil
    if menu=="details" and next_menu~="details" then
        action("close-stats")
        stats=nil
    elseif next_menu=="details" and menu~="details" then
        action("stats")
    end
    menu,scroll=next_menu,0
end
function session.select_tab(queue)
    session.queue=queue and personal
    session.row,session.col,session.wanted=nil,0,nil
    episodes,jump_digits=nil,""
    clear_stills(0)
    visible_rows=0
    if session.queue then action("queue:page:0") end
end
local function open_episodes()
    if not has_episodes or not can_control then return end
    if menu=="episodes" then change_menu(nil);return end
    change_menu("episodes")
    session.select_tab(false)
end
local function page_episodes(amount)
    if not episodes then return end
    local first=math.min(math.max(1,episodes.total-visible_rows+1),math.max(1,episodes.start+amount))
    if first~=episodes.start then
        if session.queue then action("queue:page:"..(first-1)) else request_episodes(first) end
    end
end
-- The player draws its own lists over the video. Move whole rows here, or
-- one page at a time in tools that show a page counter.
function session.advance_scroll(now,height)
    local pan=session.pan
    if not pan then return end
    pan.visible=false
    local dy=pan.dy
    local distance=math.max(0,math.abs(dy)-8)
    local room=dy>0 and height-pan.y-dy or pan.y+dy
    local edge=math.min(1,math.max(0,1-room/48))
    local speed=math.min(30000,distance*(4+distance*(.07+.45*edge*edge)))
    local step=menu=="tools" and 320 or menu=="episodes" and 60 or 45
    if distance==0 or dy*pan.amount<0 then pan.amount=0 end
    pan.amount=pan.amount+math.min(.1,now-pan.time)*speed*(dy<0 and -1 or 1)/step
    pan.time=now
    local n=math.modf(pan.amount)
    if n==0 then return end
    pan.amount=pan.amount-n
    if menu=="episodes" then page_episodes(n)
    elseif menu=="tools" then
        tools.key(n<0 and "wheel-up" or "wheel-down")
        tools.keyboard=false
    else scroll=scroll+n end
end
local function select_episode(n)
    if not episodes or n<1 or n>episodes.total or not can_control then return end
    if session.queue then
        action("queue:play:"..episodes.revision..":"..(n-1))
        change_menu(nil)
        return
    end
    if n~=episodes.current then action("episode:"..n) end
    change_menu(nil)
end
mp.register_script_message("nen-permissions",function(host,allow_pause,next_available)
    can_control=host=="true"
    if next_available then options.next=can_control and next_available or "false" end
    can_pause=can_control or allow_pause=="true"
    if not can_control and (menu=="speed" or menu=="episodes") then
        preview_speed,drag=nil,nil
        change_menu(nil)
    end
end)
local function choose_action(index)
    change_menu(nil)
    action(context_actions[index][2])
end
local function time_text(seconds)
    seconds = math.max(0, math.floor(seconds))
    local hours = math.floor(seconds / 3600)
    return (hours>0 and hours..":" or "")..string.format("%02d:%02d", math.floor(seconds / 60)%60, seconds % 60)
end

local function safe_text(text)
    return mp.command_native({"escape-ass", text}) or ""
end

local function shorten(value, limit)
    local count=0
    for i in value:gmatch("()[%z\1-\127\194-\244]") do
        count=count+1
        if count>limit then return value:sub(1,i-1).."…" end
    end
    return value
end

local function pause()
    if not can_pause then return end
    if options.together=="true" then action("pause") else mp.commandv("cycle","pause") end
end

local key_target, key_time
local function jump(seconds)
    key_target=nil
    if not can_control then return end
    local target=math.max(0,math.min(seconds,mp.get_property_number("duration",seconds)))
    if options.together=="true" then action("seek:"..target)
    else mp.commandv("seek",target,"absolute+exact") end
end

local function seek_key(direction)
    if not can_control then return end
    local now=mp.get_time()
    local pos=mp.get_property_number("time-pos")
    -- The playhead can still be on the old frame when a second key arrives.
    if key_target and (now-key_time<.2 or (now-key_time<2 and mp.get_property_native("seeking"))) then
        pos=key_target
    end
    if not pos then return end
    local delta=direction*options.seek_seconds
    local target=math.max(0,math.min(pos+delta,mp.get_property_number("duration",pos+delta)))
    if direction<0 then tools.replay(pos) end
    jump(target)
    key_target,key_time=target,now
    message=string.format("%+d s   %s",delta,time_text(target))
    until_time=now+.8
end

mp.register_event("seek",function() session.replay_request=nil end)
function session.replay()
    if not solo then tools.open("lines");return end
    change_menu(nil)
    local pos=mp.get_property_number("time-pos")
    if not pos then return end
    key_target=nil
    tools.replay(pos)
    if mp.get_property_number("sid") and mp.get_property_native("sub-visibility",true) then
        -- mpv reports success even if no earlier cue exists. A seek event
        -- confirms it moved, including while the decoder has no time-pos.
        local request={}
        session.replay_request=request
        mp.commandv("sub-seek",-1)
        mp.add_timeout(.15,function()
            if session.replay_request~=request then return end
            session.replay_request=nil
            if not mp.get_property_native("seeking") and mp.get_property_number("time-pos",pos)>=pos-.001 then
                seek_key(-1)
            end
        end)
        return
    end
    seek_key(-1)
end
function session.boost(on)
    if not solo then return end
    if on and not session.normal then
        local rate=mp.get_property_number("speed",1)
        if rate>=2 then return end
        session.normal=rate
        mp.set_property_number("speed",2)
    elseif not on and session.normal then
        mp.set_property_number("speed",session.normal)
        session.normal=nil
    end
end
local function speed(value)
    if not can_control then return end
    if options.together=="true" then action("speed:"..value)
    elseif mp.set_property_number("speed",value) then
        session.normal=nil
        action("speed-choice:"..value)
    end
end

-- Keep typed text separate from the live setting until the edit is complete.
-- In particular, typing 1 then 0 should only send one speed change to a room.
local function finish_number(dismiss)
    local field=numeric
    local value=tonumber(field.raw)
    if not value or value<field.min or value>field.max then
        if not dismiss then
            field.error,field.replace=true,true
            return
        end
    elseif value~=field.original then
        field.apply(value)
    end
    numeric=nil
end

local function number_key(key)
    local f=numeric
    if key=="escape" then numeric=nil;return end
    if key=="enter" or key=="tab" then finish_number(false);return end
    local s,p=f.raw,f.cursor
    if key=="left" or key=="right" or key=="home" or key=="end" then
        if key=="home" or (key=="left" and f.replace) then p=0
        elseif key=="end" or f.replace then p=#s
        else p=math.min(#s,math.max(0,p+(key=="left" and -1 or 1))) end
    elseif key=="backspace" or key=="delete" then
        if f.replace then s,p="",0
        elseif key=="backspace" and p>0 then s,p=s:sub(1,p-1)..s:sub(p+1),p-1
        elseif key=="delete" then s=s:sub(1,p)..s:sub(p+2) end
    elseif key:match("^%d$") or (key=="." and f.decimals>0) or (key=="-" and f.min<0) then
        if f.replace then s,p="",0 end
        local next_text=s:sub(1,p)..key..s:sub(p+1)
        local fraction=next_text:match("%.(%d*)$") or ""
        if #next_text>7 or #fraction>f.decimals or not next_text:match("^%-?%d*%.?%d*$") then return end
        s,p=next_text,p+1
    else return end
    f.raw,f.cursor,f.replace,f.error=s,p,false,false
end

-- Decode only after the pointer settles. Keep a bounded cache per episode.
local frame, shown, request, changed_at, failed
local render
local cache, order = {}, {}
local function show_preview(bucket, x, y)
    if not preview_dir or not mpv then return end
    if frame ~= bucket then
        frame,changed_at,failed = bucket,mp.get_time(),nil
        if request then mp.abort_async_command(request) end
        if shown then mp.commandv("overlay-remove", 1); shown=nil end
    end
    if not frame then return end
    local path=preview_dir.."/"..bucket..".bgra"
    if cache[bucket] then
        if shown~=x..":"..y then
            mp.commandv("overlay-add",1,x,y,path,0,"bgra",192,108,768)
            shown=x..":"..y
        end
        return
    end
    if request or failed or mp.get_time()-changed_at < .08 then return end
    local src=mp.get_property("path")
    if not src then return end
    local timeout
    local args={
        mpv,"--no-config","--no-terminal","--no-audio","--no-sub","--load-scripts=no",
        -- The Windows build stays idle after EOF unless explicitly told to exit.
        -- Limit read-ahead so a hover does not compete with the main stream.
        "--idle=no","--keep-open=no","--force-window=no","--ytdl=no","--access-references=no",
        "--cache=no","--demuxer-readahead-secs=0","--vd-lavc-threads=2",
        "--audio-file-auto=no","--sub-auto=no","--input-media-keys=no",
        "--frames=1","--start="..(bucket*5),"--hr-seek=no","--network-timeout=4",
        "--vf=lavfi=[scale=192:108:force_original_aspect_ratio=decrease,pad=192:108:(ow-iw)/2:(oh-ih)/2,format=bgra]",
        "--of=rawvideo","--ovc=rawvideo","--o="..path,"--",src
    }
    local proxy=os.getenv("NEN_MEDIA_PROXY")
    if proxy and proxy~="" then
        table.insert(args,2,"--http-proxy="..proxy)
        table.insert(args,2,"--curl-enabled=yes")
        table.insert(args,2,"--tls-verify=yes")
    end
    if src:find("https://drive.usercontent.google.com/",1,true)==1 then
        -- Use the same bounded reads as playback for a single preview frame.
        table.insert(args,2,"--curl-max-request-size=4MiB")
        table.insert(args,2,"--curl-buffer-size=1MiB")
        table.insert(args,2,"--curl-max-redirects=0")
        table.insert(args,2,"--tls-verify=yes")
    end
    request=mp.command_native_async({name="subprocess", playback_only=true, args=args},function(ok,result)
        request=nil
        timeout:kill()
        local f=io.open(path,"rb")
        local valid=f and f:seek("end")==192*108*4
        if f then f:close() end
        if not (ok and result and result.status==0 and valid) then
            os.remove(path)
            -- A missing torrent piece can become available on the next hover.
            failed=frame==bucket
            return
        end
        cache[bucket]=true
        table.insert(order,bucket)
        if #order>120 then
            local first=table.remove(order,1)
            cache[first]=nil
            os.remove(preview_dir.."/"..first..".bgra")
        end
        if frame==bucket then render() end
    end)
    timeout=mp.add_timeout(6,function() mp.abort_async_command(request) end)
end

local markers,skipped,ignored,undo = {},{},{},nil
local kinds = {"op","ed","mixed-op","mixed-ed","recap"}
local segments_for_playback = {}
-- Network markers and chapters can arrive in either order. A broad mixed
-- ending must not offer a second skip over a scene in this cut.
local function protect_scene()
    local start=session.scene_start
    if not start then return end
    for _,kind in ipairs({"ed","mixed-ed"}) do
        local m=markers[kind]
        if m and not m.manual then
            if m.start>=start or (kind=="mixed-ed" and markers.ed) then
                markers[kind]=nil
            else
                m.stop=math.min(m.stop,start)
            end
        end
    end
end
-- A chapter and a mixed cut can describe the same intro or outro. Prefer
-- manual timings, then the plain cut. Keep both entries in the timing editor.
local function update_markers()
    protect_scene()
    segments_for_playback.recap=markers.recap
    for _,kind in ipairs({"op","ed"}) do
        local alt="mixed-"..kind
        local plain,mixed=markers[kind],markers[alt]
        if plain and mixed and plain.start<mixed.stop and mixed.start<plain.stop then
            if mixed.manual and not plain.manual then plain=nil else mixed=nil end
        end
        segments_for_playback[kind],segments_for_playback[alt]=plain,mixed
    end
end
local function chapter_markers()
    local chapters=mp.get_property_native("chapter-list",{})
    session.scene_start,session.after_credits=nil,nil
    for i,c in ipairs(chapters) do
        local title=(c.title or ""):lower():gsub("^%s+","")
        local head=title:match("^([%a]+)") or ""
        local kind=({op="op",opening="op",intro="op",ed="ed",ending="ed",outro="ed",recap="recap"})[head]
        local stop=chapters[i+1] and chapters[i+1].time or mp.get_property_number("duration",0)
        if kind=="ed" and chapters[i+1] then
            session.scene_start,session.after_credits=stop,stop
        elseif title:match("^post[%s_%-]*credit") or title:match("^after[%s_%-]*credit") then
            session.scene_start=session.scene_start or c.time
            session.after_credits=stop
        elseif session.scene_start and head~="preview" and head~="trailer" and head~="endcard"
            and not title:match("^next%s+episode%s+preview") then
            -- Unknown chapters can contain more than one scene.
            session.after_credits=math.max(session.after_credits,stop)
        end
        if kind and stop>c.time and not (markers[kind] and markers[kind].manual) then markers[kind]={kind=kind,start=c.time,stop=stop} end
    end
    update_markers()
end
mp.observe_property("chapter-list","native",chapter_markers)
mp.observe_property("duration","number",chapter_markers)
mp.register_script_message("nen-markers",function(value)
    for _,m in ipairs(require("mp.utils").parse_json(value) or {}) do
        if m.manual or not markers[m.kind] then markers[m.kind]=m end
    end
    update_markers()
end)
local function skip_name(m)
    if not m then return nil end
    if m.kind=="recap" then return "recap" end
    if m.kind=="op" or m.kind=="mixed-op" then return "intro" end
    if m.kind=="ed" or m.kind=="mixed-ed" then return "outro" end
end
-- Mixed endings may include dialogue over the credits. Keep those manual.
local auto_skip = {
    op=options.skip_intros=="true", ["mixed-op"]=options.skip_intros=="true",
    ed=options.skip_outros=="true", recap=options.skip_recaps=="true"
}
local function skip(m)
    skipped[m.kind]=true
    local duration=mp.get_property_number("duration",0)
    if solo and skip_name(m)=="outro" and duration>0 and m.stop>=duration-.25 and not session.scene_start then
        -- Seeking past the last frame may close mpv without a final position.
        action("finish-outro")
        return
    end
    undo=mp.get_property_number("time-pos",0)
    jump(m.stop)
end
local function active_marker(time)
    if not can_control then return end
    for _,kind in ipairs(kinds) do
        local m=segments_for_playback[kind]
        if m and m.start and m.stop and time>=m.start and time<m.stop and not ignored[kind] then
            if solo and auto_skip[kind] and not skipped[kind] and not mp.get_property_native("pause") then
                skip(m)
                return
            end
            return m
        end
    end
end
-- Only announce the same, currently actionable segment used by the overlay.
-- In particular, never accept a target time from a paired device.
local function phone_marker(m)
    if not tools.phone then m=nil end
    if session.phone_marker~=m then
        session.phone_marker=m
        action("phone-skip:"..(skip_name(m) or ""))
    end
end
mp.register_script_message("nen-phone-skip",function(name)
    local m=session.phone_marker
    if not m or not tools.phone or not can_control or skip_name(m)~=name
        or menu or drag or tools.loop or tools.catch_up or segments_for_playback[m.kind]~=m or ignored[m.kind]
        or not mp.get_property_native("video-params") or mp.get_property_native("seeking")
        or mp.get_property_native("paused-for-cache") then return end
    local pos=mp.get_property_number("time-pos",-1)
    if pos>=m.start and pos<m.stop then
        phone_marker(nil)
        skip(m)
    end
end)
local opacity,last=1,activity
local toast,slider={until_time=0},{until_time=0}
local previous_volume=100
local volume_max=mp.get_property_number("volume-max",100)
-- Keep normal volume easy to select even with a very high custom limit.
local function volume_fraction(v)
    if volume_max<=200 then return v/volume_max end
    if v<=100 then return v/200 end
    return .5+(v-100)/((volume_max-100)*2)
end
local function level()
    return mp.get_property_native("mute") and 0 or math.min(volume_max,mp.get_property_number("volume",80))
end
local function volume_to(value,feedback)
    local before=level()
    local volume=math.min(volume_max,math.max(0,math.floor(value+.5)))
    if before>0 and before~=volume then previous_volume=before end
    -- Set the level before clearing mute so there is no burst of sound.
    mp.set_property_number("volume",volume)
    mp.set_property_native("mute",false)
    local now=mp.get_time()
    if feedback then
        if slider.until_time<=now then slider.start=now end
        slider.until_time=now+.85
    end
    if feedback=="toast" then
        if toast.until_time<=now then toast.start=now end
        toast.until_time=now+1.5
        toast.from,toast.change=before,now
    end
end
local function toggle_mute()
    volume_to(level()>0 and 0 or previous_volume)
end
local timer
local video_heading,video_subtitle
mp.register_script_message("nen-heading",function(heading,subtitle)
    video_heading=heading:gsub("[%c]"," ")
    video_subtitle=subtitle:gsub("[%c]"," ")
end)
local loading_scale=1
mp.register_script_message("nen-window",function(small,pin,scale)
    loading_scale=tonumber(scale) or 1
    mini,pinned=small=="true",pin=="true"
    activity=mp.get_time()
end)
-- Chromium uses cubic-bezier(.25,.1,.25,1) for opacity transitions.
local function ease(x)
    local t=x
    for _=1,5 do
        local err=((t-.75)*t+.75)*t-x
        t=math.max(0,math.min(1,t-err/(3*t*t-1.5*t+.75)))
    end
    return ((-1.7*t+2.4)*t+.3)*t
end
local function feedback_opacity(widget,now)
    if not widget.start or now>=widget.until_time+.18 then return 0 end
    if reduced_motion then return now<widget.until_time and 1 or 0 end
    if now>=widget.until_time then return 1-ease((now-widget.until_time)/.18) end
    return ease(math.min(1,(now-widget.start)/.18))
end
local fade_time,fade_start,fade_target=activity,1,1
-- Reserve a full glyph for wide characters. Never cut a UTF-8 sequence.
local function fit_row(value, width, size)
    local used,cut=0,0
    for i,ch in value:gmatch("()([%z\1-\127\194-\244])") do
        local advance=ch:byte()>=224 and 1.05 or ch:match("[ .ilIjtfr:,]") and .34
            or ch:match("[WMwm]") and .91 or ch:match("[A-Z]") and .72 or .57
        used=used+advance*size
        if used>width then return value:sub(1,cut).."…" end
        if used<=width-size then
            local b=ch:byte()
            cut=i+(b>=240 and 3 or b>=224 and 2 or b>=194 and 1 or 0)
        end
    end
    return value
end
local function episode_title(value,width)
    local first=fit_row(value,width,13)
    if first==value then return first end
    local head=first:sub(1,-4)
    local split=head:match("^.*()%s")
    if not split or split<#head/2 then split=#head+1 end
    return head:sub(1,split-1),fit_row(value:sub(split):gsub("^%s+",""),width,13)
end
-- The popup is separate from the fading toolbar. Cache its ASS drawing while
-- the marker is active, including the label-dependent width of the button.
local popup_width = {["Skip intro"]=137, ["Skip outro"]=142, ["Skip recap"]=142, ["Play next episode"]=solo and 186 or 146}
local popup_cache = {}
local function popup(label,x,y,dismiss)
    local cached=popup_cache[label]
    if cached and cached.x==x and cached.y==y then return cached.data end
    local width=popup_width[label]
    local p=assdraw.ass_new()
    local function capsule(offset,style)
        p:new_event()
        p:append(string.format("{\\an7\\pos(%d,%d)\\shad0%s}",x+1,y-23+offset,style))
        p:draw_start()
        p:round_rect_cw(0,0,width-2,46,23)
        p:draw_stop()
    end
    -- libass draws the stroke outside the fill. Blend CSS #ffffff70 over
    -- #151914e6 for the outline, and keep the shadow outside the button.
    local clip=assdraw.ass_new()
    clip.scale=1
    clip:round_rect_cw(x,y-24,x+width,y+24,24)
    capsule(6,"\\bord0\\blur11\\1c&H000000&\\1a&HBB&\\iclip("..clip.text..")")
    capsule(0,"\\bord1\\1c&H141915&\\1a&H19&\\3c&H828582&\\3a&H0E&")
    p:new_event()
    p:append(string.format("{\\an4\\pos(%d,%.1f)\\fnSegoe UI\\fs18.75\\bord0\\shad0\\1c&HFFFFFF&}%s",x+19,y-.5,label))
    if dismiss then
        p:new_event()
        p:append(string.format("{\\an7\\pos(%d,%d)\\bord0\\shad0\\1c&HC7D1CC&\\p1}",x+width-27,y-5))
        p:append("m 0 1 l 1 0 5 4 9 0 10 1 6 5 10 9 9 10 5 6 1 10 0 9 4 5{\\p0}")
    end
    popup_cache[label]={x=x,y=y,data=p.text}
    return p.text
end

local languages={jpn="Japanese",ja="Japanese",eng="English",en="English",spa="Spanish",es="Spanish",
    fra="French",fre="French",fr="French",deu="German",ger="German",de="German",ita="Italian",it="Italian",
    por="Portuguese",pt="Portuguese",zho="Chinese",chi="Chinese",zh="Chinese",kor="Korean",ko="Korean",
    rus="Russian",ru="Russian",ara="Arabic",ar="Arabic",hin="Hindi",hi="Hindi"}
local function language_from_title(title)
    for _,name in pairs(languages) do
        if title:find("%f[%a]"..name:lower().."%f[%A]") then return name end
    end
end
local function track_name(track,subtitles)
    local title=(track.title or ""):gsub("%s+[Ss][Uu][Bb][Ss]%f[%W]","")
    local code=(track.lang or ""):lower():match("^[a-z]+")
    local language=languages[code] or languages[title:lower()]
    if not subtitles then
        language=language or language_from_title(title:lower())
        if track["visual-impaired"] or title:lower():find("audio description") then return (language or "Audio").." · Description" end
        if language=="Japanese" then return "Japanese/Native" end
        return language or "Track "..track.id
    end
    if title=="" then return language or track.lang or "Track "..track.id end
    local key=title:lower()
    if language and (key=="forced" or key=="sdh" or key=="cc" or key=="signs") then
        return language.." ("..title..")"
    end
    return title
end

-- mpv assigns track IDs per file. Carry the user's explicit choice across
-- files by language and title, including signs-only and accessibility tracks.
local function subtitle_info(t)
    local title=(t.title or ""):lower():gsub("%s+"," "):match("^%s*(.-)%s*$")
    local code=(t.lang or ""):lower():match("^[a-z]+")
    if code=="und" then code=nil end
    local lang=languages[code] or code or languages[title] or language_from_title(title) or ""
    local kind=t.forced or title:find("signs") or title:find("forced")
    if t.type=="audio" then
        local ad=t["visual-impaired"] or title:find("audio description",1,true) or title:find("descriptive audio",1,true)
        return {lang=lang,title=title,kind=title:find("commentary",1,true) and "commentary" or ad and "description" or "full"}
    end
    local access=t["hearing-impaired"] or title:find("sdh") or title:find("closed captions") or title=="cc"
    return {lang=lang,title=title,kind=kind and "forced" or access and "sdh" or "full"}
end

local function set_primary(id)
    if mp.get_property_number("secondary-sid")==id then
        mp.set_property("secondary-sid","no")
        mp.set_property_native("sub-visibility",true)
    end
    return mp.set_property("sid",tostring(id))
end

local function select_track(track,index,subtitles)
    if subtitles then
        if not set_primary(track.id) then return end
    elseif not mp.set_property("aid",tostring(track.id)) then return end
    if track.id=="no" then tools.manual(true,"off");action("sub-choice:off");return end
    local info=subtitle_info(track)
    -- The position only breaks ties, including tracks without any labels.
    info.index=index
    local choice=require("mp.utils").format_json(info)
    if choice then tools.manual(subtitles,choice);action((subtitles and "sub-choice:" or "audio-choice:")..choice) end
end

local function restore_track(kind,property,preference)
    local function apply(choice)
        local wanted=require("mp.utils").parse_json(choice)
        if type(wanted)~="table" then return end
        local best,score,index=nil,0,0
        for _,track in ipairs(mp.get_property_native("track-list",{})) do
            if track.type==kind then
                index=index+1
                local info=subtitle_info(track)
                local same_title=info.title==wanted.title and info.title~=""
                local same_lang=info.lang==wanted.lang
                local rank=0
                if same_lang and (info.lang~="" or same_title) then
                    rank=1+(info.kind==wanted.kind and 2 or 0)+(same_title and 4 or 0)
                elseif same_title and (info.lang=="" or wanted.lang=="") then
                    rank=2
                elseif same_lang and info.title=="" and wanted.title=="" and info.kind==wanted.kind and index==wanted.index then
                    rank=1
                end
                if wanted.kind and info.kind~=wanted.kind then rank=0 end
                if rank>score or (rank>0 and rank==score and index==wanted.index) then
                    best,score=track.id,rank
                end
            end
        end
        if best and kind=="sub" then return set_primary(best) end
        if best then return mp.set_property_number(property,best) end
        if kind=="audio" and wanted.kind=="description" then
            message,until_time="Saved audio description unavailable for this language",mp.get_time()+3
        end
    end
    if kind=="audio" then mp.register_script_message("nen-source-audio",apply) end
    if preference and preference~="" and preference~="off" then
        mp.register_event("file-loaded",function() apply(preference) end)
    end
    return apply
end
local restore_sub=restore_track("sub","sid",os.getenv("NEN_SUBTITLE_CHOICE"))
restore_track("audio","aid",os.getenv("NEN_AUDIO_CHOICE"))
tools.install({solo=solo,private=options.private=="true",series=options.series=="true",
    language=function(lang) return languages[(lang or ""):lower()] end,info=subtitle_info,
    name=track_name,action=action,time=time_text,menu=change_menu,jump=jump,replay=session.replay,
    announce=function(label) session.announce(label) end,
    focus=function() return session.focus end,
    mini=function() return mini end,
    parent=function() return tools.panel=="stop" and "sleep" or session.parent end,
    fit=fit_row,wrap=episode_title,shorten=shorten,restore=restore_sub,
    notice=function(s) message=s;until_time=mp.get_time()+2.6 end})

-- The video child covers the main window, so keep the dialog and its input
-- on the same surface as the transport controls.
local segments = {"Opening","Ending","Mixed opening","Mixed ending","Recap"}
local edit
local function open_editor(pos,total)
    edit={index=1,field=1,values={tostring(math.floor(pos)),tostring(math.min(math.floor(pos+90),total))},duration=total}
    change_menu("markers")
end
local function select_segment(index)
    local m=markers[kinds[index]]
    edit.index,edit.open,edit.error=index,false,nil
    if m then edit.values={tostring(m.start),tostring(m.stop)} end
end
local function confirm_times()
    local first,last=tonumber(edit.values[1]),tonumber(edit.values[2])
    if not first or not last or first<0 or last>edit.duration or first>=last then
        edit.error="Enter a start and a later end within the video."
        return
    end
    local kind=kinds[edit.index]
    markers[kind]={kind=kind,start=first,stop=last,manual=true}
    update_markers()
    ignored[kind],skipped[kind]=nil,nil
    action("marker:"..kind..":"..first..":"..last)
    change_menu(nil)
end
local function edit_key(key)
    if key=="escape" then
        if edit.open then edit.open=false else change_menu(nil) end
    elseif key=="tab" or key=="backtab" then
        edit.open,edit.field,edit.replace=false,(edit.field+(key=="tab" and 0 or 2))%4+1,true
    elseif edit.field==1 then
        if key=="enter" or key=="pause" then edit.open=not edit.open
        elseif key=="up" or key=="down" then
            local open=edit.open
            select_segment(math.max(1,math.min(5,edit.index+(key=="up" and -1 or 1))))
            edit.open=open
        end
    elseif key=="enter" or (edit.field==4 and key=="pause") then confirm_times()
    elseif edit.field<4 then
        local index=edit.field-1
        local v=edit.values[index]
        if key=="backspace" then v=edit.replace and "" or v:sub(1,-2)
        elseif key=="up" or key=="down" then
            v=string.format("%.1f",math.max(0,math.min(edit.duration,(tonumber(v) or 0)+(key=="up" and .1 or -.1))))
        elseif key:match("^[0-9.]$") then
            if edit.replace then v="" end
            if #v<9 and (v..key):match("^%d*%.?%d*$") then v=v..key end
        else return end
        edit.values[index],edit.replace,edit.error=v,false,nil
    end
end


function session.announce(label)
    if label~=session.spoken then
        session.spoken=label
        action("focus:"..(label or ""))
    end
end

local highlights={}
render=function()
    local w, h = mp.get_osd_size()
    if not w or w < 2 or h < 2 then return end
    local mx,my=w*pointer_x,h*pointer_y
    if session.focus or tools.keyboard or context_focus and menu=="context" then mx,my=-100,-100 end
    session.nav,session.gather={},false
    buttons = {}
    local now=mp.get_time()
    session.advance_scroll(now,h)
    local loading=not mp.get_property_native("video-params") or mp.get_property_native("paused-for-cache") or mp.get_property_native("seeking")
    local pos=preview_time or mp.get_property_number("time-pos",0)
    local total=mp.get_property_number("duration",0)
    tools.tick(now,mp.get_property_number("time-pos",0))
    local current=not menu and not tools.loop and not tools.catch_up and not loading and not drag and active_marker(pos)
    phone_marker(current or nil)
    -- Dismissing the outro must not offer Next over the same credits.
    -- Without an ending marker, keep the usual last-15-seconds fallback.
    local near_end=not tools.loop and not tools.catch_up and can_control and options.next=="true" and session.sleep~="end" and total>0 and total-pos<=15
        and not loading and not drag and not current
        and (not session.after_credits or pos>=session.after_credits)
        and (not segments_for_playback.ed or pos>=segments_for_playback.ed.stop)
        and (not segments_for_playback["mixed-ed"] or pos>=segments_for_playback["mixed-ed"].stop)
    local returning=tools.return_to and now<tools.return_until
    if returning then
        -- The opening replay offer belongs to the saved position.
        tools.prompt=nil
    elseif tools.prompt and not loading and pos>0 then
        if tools.prompt==true then tools.prompt=now+7
        elseif tools.prompt<=now then tools.prompt=nil end
    end
    local visible=menu or session.focus or tools.prompt or drag or returning or loading or mp.get_property_native("pause") or now-activity < 3
    last=now
    local prior=opacity
    local target=visible and 1 or 0
    if fade_target~=target then
        fade_start,fade_target,fade_time=opacity,target,now
    end
    if not visible then session.set_cursor("hide-cursor") end
    local elapsed=math.min(1,(now-fade_time)/.18)
    if reduced_motion or elapsed>=1 then opacity=target
    else opacity=fade_start+(target-fade_start)*ease(elapsed) end
    if timer then timer.timeout = (session.pan or opacity~=target) and 1/60 or (opacity==0 and .25 or .1) end
    tools.safe_margin(h,opacity>0)
    if opacity==0 and not current and not near_end then
        if prior>0 or overlay.data~="" then overlay:remove();overlay.data="";show_preview(nil) end
        return
    end
    local function fade(alpha)
        return math.floor(255-(255-(alpha or 0))*opacity)
    end
    local a = assdraw.ass_new()
    local function rect(x,y,x2,y2,colour,alpha)
        a:new_event()
        a:append(string.format("{\\an7\\pos(0,0)\\bord0\\shad0\\1c&H%s&\\1a&H%02X&}",colour,fade(alpha)))
        a:draw_start(); a:rect_cw(x,y,x2,y2); a:draw_stop()
    end
    local function round(x,y,x2,y2,radius,colour,alpha)
        a:new_event()
        a:append(string.format("{\\an7\\pos(0,0)\\bord0\\shad0\\1c&H%s&\\1a&H%02X&}",colour,fade(alpha)))
        a:draw_start();a:round_rect_cw(x,y,x2,y2,radius);a:draw_stop()
    end
    local function shadow(x,y,x2,y2,r,offset,blur)
        a:new_event()
        a:append(string.format("{\\an7\\pos(0,%d)\\bord0\\shad0\\blur%d\\1c&H000000&\\1a&H%02X&}",offset,blur,fade(119)))
        a:draw_start();a:round_rect_cw(x,y,x2,y2,r);a:draw_stop()
    end
    local function text(x,y,value,size,align,font,colour,clip)
        a:new_event()
        -- Request the weight on the family. Registering a bold face as
        -- regular first can make libass reuse it for all other labels.
        local weight=font=="Segoe UI Bold" and 700 or font=="Segoe UI Semibold" and 600 or 400
        if weight==700 then font="Segoe UI" end
        a:append(string.format("{\\an%d\\pos(%.1f,%.1f)\\fn%s\\b%d\\fs%d\\bord0\\shad0\\1c&H%s&\\alpha&H%02X&}",align or 4,x,y,font or "Segoe UI",weight,(font=="Segoe MDL2 Assets" and size or math.floor(size*1.24)),colour or "F4F8F7",fade()))
        if clip then a:append(string.format("{\\clip(0,0,%d,%d)}",clip,h)) end
        a:append(safe_text(value))
    end
    local function tooltip(x,y,half,label)
        local cx=math.max(half+8,math.min(w-half-8,x))
        shadow(cx-half,y-16,cx+half,y+16,5,2,6)
        round(cx-half,y-16,cx+half,y+16,5,"2B1F21")
        text(cx,y,label,13,5,"Segoe UI Semibold","F2EBEE")
    end
    local function hit(x,y,x2,y2,callback,dragging,label)
        local b={x=x,y=y,x2=x2,y2=y2,run=callback,drag=dragging,label=label}
        buttons[#buttons+1]=b
        if not dragging and (not menu or session.gather) then session.nav[#session.nav+1]=b end
    end
    -- Same 24-pixel paths as the desktop player. Do not rely on an icon font.
    local timeline_y=h-((mini or w<640) and 71 or (w<950 and 77 or 81))
    local function icon(x,y,label,callback)
        local disabled=(label=="Play / Pause" and not can_pause) or
            ((label=="Next episode" or label=="Playback speed") and not can_control)
        local normal_opacity=opacity
        if disabled then opacity=opacity*.45 end
        local hover=not disabled and not drag and mx>=x-19 and mx<x+19 and my>=y-19 and my<y+19
        local key=label..(y>h/2 and "-bottom" or "-top")
        local hl=highlights[key]
        if hover and not hl then
            hl={start=now,on=true,level=0,from=0}
            highlights[key]=hl
        end
        if hl then
            if hl.on~=hover then hl.start,hl.on,hl.from=now,hover,hl.level end
            local t=reduced_motion and 1 or math.min(1,(now-hl.start)/.14)
            hl.level=hl.from+((hover and 1 or 0)-hl.from)*ease(t)
            if t<1 and timer then timer.timeout=1/60 end
            if hl.level>0 then
                round(x-19,y-19,x+19,y+19,5,"FFFFFF",255-math.floor(27*hl.level))
            elseif not hover then highlights[key]=nil end
        end
        local function path(shape,solid)
            a:new_event()
            a:append(string.format("{\\an7\\pos(%.1f,%.1f)\\bord%.1f\\shad0\\1c&HF0F5F3&\\3c&HF0F5F3&\\1a&H%02X&\\3a&H%02X&\\p1}",x-12,y-12,solid and 0 or .8,solid and fade() or 255,fade()))
            a:append(shape.."{\\p0}")
        end
        local function bar(l,t,r,b) rect(x-12+l,y-12+t,x-12+r,y-12+b,"F0F5F3") end
        local function box(l,t,r,b)
            bar(l,t,r,t+1.6); bar(l,b-1.6,r,b); bar(l,t,l+1.6,b); bar(r-1.6,t,r,b)
        end
        if label=="Pin on top" then
            if pinned then rect(x-19,y-19,x+19,y+19,"C8A2B5",195) end
            path("m 9 3 l 15 3 14 9 18 13 18 15 6 15 6 13 10 9 9 3")
            bar(11.2,15,12.8,21)
        elseif label=="Mini player" then
            path("m 5 4 l 19 4 b 20 4 21 5 21 6 l 21 18 b 21 19 20 20 19 20 l 5 20 b 4 20 3 19 3 18 l 3 6 b 3 5 4 4 5 4")
            -- A nested contour with the same winding vanishes in libass.
            box(11.2,11.2,19.8,18.8)
        elseif label=="Fullscreen" then
            for _,sx in ipairs({-1,1}) do for _,sy in ipairs({-1,1}) do
                local xx,yy=12+sx*9,12+sy*9
                bar(math.min(xx,xx-sx*6)-.8,yy-.8,math.max(xx,xx-sx*6)+.8,yy+.8)
                bar(xx-.8,math.min(yy,yy-sy*6),xx+.8,math.max(yy,yy-sy*6))
            end end
        elseif label=="Back" then path("m 14 4 l 15 5 8 12 15 19 14 20 6 12",true)
        elseif label=="Play / Pause" then
            if mp.get_property_native("pause") then path("m 8 4 l 20 12 8 20",true)
            else bar(6,4,10,20);bar(14,4,18,20) end
        elseif label=="Episodes" then
            for _,t in ipairs({5,11,17}) do bar(3,t,5,t+1.7);bar(8,t,21,t+1.7) end
        elseif label=="Next episode" then path("m 5 5 l 16 12 5 19 5 5"); bar(18.2,5,19.8,19)
        elseif label=="Change source" then
            for _,t in ipairs({5,14}) do box(3.2,t-.8,20.8,t+5.8);bar(6.2,t+2,7.8,t+3) end
        elseif label=="Playback speed" then
            path("m 4 18 b 1 12 5 5 12 5 19 5 23 12 20 18 23 12 19 5 12 5 5 5 1 12 4 18 m 12 13 l 17 7 12 13 m 10 13 b 10 10 14 10 14 13 14 16 10 16 10 13")
        elseif label=="Audio tracks" then
            for i,dy in ipairs({2,6,9,5,2}) do bar(i*4-.8,12-dy,i*4+.8,12+dy) end
        elseif label=="Subtitles" then
            path("m 5 5 l 19 5 b 20 5 21 6 21 7 l 21 17 b 21 18 20 19 19 19 l 5 19 b 4 19 3 18 3 17 l 3 7 b 3 6 4 5 5 5")
            bar(6,10.2,11,11.8);bar(14,10.2,18,11.8);bar(6,14.2,9,15.8);bar(12,14.2,18,15.8)
        elseif label=="More" then
            for _,cx in ipairs({x-7,x,x+7}) do round(cx-1.8,y-1.8,cx+1.8,y+1.8,1.8,"F0F5F3") end
        elseif label=="Mute" then
            path("m 3 9 l 7 9 12 5 12 19 7 15 3 15 3 9")
            if not mp.get_property_native("mute") and mp.get_property_number("volume",80)>0 then
                path("m 15 8 b 17 10 17 14 15 16 l 16 17 b 19 14 19 10 16 7 m 18 5 b 22 9 22 15 18 19 l 19 20 b 24 15 24 9 19 4",true)
            else path("m 15 9 l 16 8 19 11 22 8 23 9 20 12 23 15 22 16 19 13 16 16 15 15 18 12",true) end
        end
        opacity=normal_opacity
        if not disabled then hit(x-20,y-20,x+20,y+20,callback,false,label) end
        if hover and not menu and now-hl.start>=.28 then
            local tip=label
            if label=="Play / Pause" then tip=mp.get_property_native("pause") and "Play" or "Pause"
            elseif label=="Mute" and mp.get_property_native("mute") then tip="Unmute" end
            tooltip(x,y>h/2 and timeline_y-35 or y+44,math.max(32.5,#tip*3.25+12),tip)
        end
    end
    local preview_x,preview_covers_center
    local function prompts()
        if menu or (not current and not near_end) then return end
        local inset=w<420 and 12 or 34
        local py=math.max(78,h-184)
        if returning and py+24>=timeline_y-58 then return end
        local function clear_of_preview(left,right)
            return not preview_x or preview_x+100<=left or preview_x-100>=right
        end
        if current then
            local kind=current.kind
            local ending=kind:match("ed$")
            local label="Skip "..(skip_name(current) or "intro")
            local left=ending and w-inset-popup_width[label] or inset
            local right=left+popup_width[label]
            if clear_of_preview(left,right) then
                a:new_event()
                a:append(popup(label,left,py,true))
                hit(left,py-24,right-42,py+24,function() skip(current) end,false,label)
                hit(right-42,py-24,right,py+24,function() ignored[kind]=true end,false,"Dismiss")
            end
        elseif near_end then
            local label="Play next episode"
            local left=w-inset-popup_width[label]
            if not clear_of_preview(left,w-inset) then return end
            a:new_event()
            a:append(popup(label,left,py,solo))
            local stop=w-inset-(solo and 42 or 0)
            hit(left,py-24,stop,py+24,function() action(solo and "story-next" or "next") end,false,label)
            if solo then
                hit(stop,py-24,w-inset,py+24,function()
                    session.sleep="end";action("sleep:end")
                end,false,"Stop after this episode")
            end
        end
    end
    local function publish()
        if session.pan and not session.pan.visible then session.pan=nil end
        if visible then session.set_cursor(session.pan and "scroll-cursor" or "show-cursor") end
        if session.focus and #session.nav>0 then
            -- Reading order also keeps the duplicated fullscreen button at the far right.
            table.sort(session.nav,function(a,b)
                local ya,yb=math.floor((a.y+a.y2)/8),math.floor((b.y+b.y2)/8)
                if ya~=yb then return ya<yb end
                return a.x<b.x
            end)
            session.index=math.min(session.index,#session.nav)
            local focus=session.nav[session.index]
            if not numeric then
                round(focus.x,focus.y,focus.x2,focus.y2,5,"E4C9CC",204)
                if not menu and focus.label then
                    local mid=(focus.x+focus.x2)/2
                    tooltip(mid,focus.y>h/2 and focus.y-21 or focus.y2+21,math.max(38,#focus.label*4+10),focus.label)
                end
            end
            session.announce(focus.label)
        end
        if overlay.res_x~=w or overlay.res_y~=h or overlay.data~=a.text then
            overlay.res_x=w;overlay.res_y=h;overlay.data=a.text;overlay:update()
        end
    end
    if menu=="markers" then
        show_preview(nil)
        local width=math.min(720,w-20)
        local l=(w-width)/2
        local height=343
        local scale=math.min(1,(h-18)/height)
        local top=(h-height*scale)/2
        local function y(t) return top+t*scale end
        local function box(x,t,x2,b,fill,border)
            if border then round(x,y(t),x2,y(b),5,"524045") end
            local pad=border and 1 or 0
            round(x+pad,y(t)+pad,x2-pad,y(b)-pad,4,fill)
        end
        local function label(x,t,str,size,strong,colour)
            text(x,y(t),str,math.max(10,math.floor(size*math.min(1,scale+.15))),4,
                strong and "Segoe UI Bold" or "Segoe UI",colour or "F2EBEE")
        end
        local left,right=l+math.min(31,width*.05),l+width-math.min(31,width*.05)
        local middle=(left+right)/2
        local function over(x,t,x2,b) return mx>=x and mx<=x2 and my>=y(t) and my<=y(b) end
        rect(0,0,w,h,"000000",102)
        round(l,top,l+width,y(height),9,"524045")
        round(l+1,top+1,l+width-1,y(height)-1,8,"3F2D30")
        hit(0,0,w,h,function() edit_key("escape") end)
        hit(l,top,l+width,y(height),function() edit.open=false end)
        label(left,39,"Edit skip times",width<390 and 21 or 26,true)
        label(right-20,39,"×",22)
        hit(right-27,y(24),right,y(54),function() change_menu(nil) end)
        label(left,79,"These times apply only to this file.",width<390 and 12 or 14,false,"D2BFC5")
        label(left,124,"Segment",13,true)
        box(left,140,right,181,over(left,140,right,181) and "4C353B" or "302520",true)
        label(left+13,160,segments[edit.index],13,true)
        local direction=edit.open and -1 or 1
        local arrow_y=y(160)
        a:new_event()
        a:append(string.format("{\\an7\\pos(%.1f,%.1f)\\bord0.6\\shad0\\3c&HF2EBEE&\\1a&HFF&\\p1}",right-23,arrow_y))
        a:append(string.format("m 0 %d l 5 %d 10 %d 5 %d{\\p0}",-2*direction,3*direction,-2*direction,3*direction))
        hit(left,y(140),right,y(181),function() edit.field=1;edit.open=not edit.open end)
        for i,name in ipairs({"Start, seconds","End, seconds"}) do
            local x,x2=i==1 and left or middle+9,i==1 and middle-9 or right
            label(x,209,name,13,true)
            box(x,225,x2,266,"302520",true)
            local value=edit.values[i]
            if edit.field==i+1 then
                if edit.replace then box(x+10,236,x+13+#value*7,255,"74556A")
                else value=value.."|" end
            end
            label(x+13,246,value,13,true)
            hit(x,y(225),x2,y(266),function() edit.open,edit.field,edit.replace=false,i+1,true end)
        end
        local hot=edit.field==4 or over(left,278,left+110,318)
        box(left,278,left+110,318,hot and "D4B4CA" or "C8A2B5")
        label(left+16,298,"Save times",15,true,"302520")
        hit(left,y(278),left+110,y(318),confirm_times)
        if edit.error then label(left,329,edit.error,11,false,"83C0DE") end
        if edit.open then
            local t=181
            box(left,t,right,t+160,"3F2D30",true)
            hit(left,y(t),right,y(t+160),function() end)
            for i,name in ipairs(segments) do
                local a=t+5+(i-1)*30
                if i==edit.index or over(left,a,right,a+30) then box(left+4,a,right-4,a+30,"4C353B") end
                label(left+13,a+15,name,12,true)
                hit(left,y(a),right,y(a+30),function() select_segment(i) end)
            end
        end
        publish()
        return
    end

    if opacity==0 then
        show_preview(nil)
        prompts()
        publish()
        return
    end
    -- Draw the shade over the decoded frame, including the letterbox.
    for i=0,39 do
        rect(0,i*3,w,(i+1)*3,"000000",85+math.floor(i*4.25))
        rect(0,h-(i+1)*4,w,h-i*4,"000000",51+math.floor(i*5.1))
    end
    if loading then
        local marker=({"|","/","\226\128\148","\\"})[reduced_motion and 1 or math.floor(now/.16)%4+1]
        text(w/2,h/2,marker.."    Loading",14*loading_scale,5,nil,"FFFFFF")
    end
    local small=mini or w<640
    local left=small and 31 or (w<950 and 39 or 49)
    local top=small and 32 or (w<950 and 38 or 46)
    local pad=small and 12 or (w<950 and 20 or 29)
    local gap=small and math.min(44,math.max(40,(w-140)/8)) or (w<950 and 43 or 50)
    local edge=small and w-31 or (w<950 and w-39 or w-59)
    -- A panel can cover part of the title and window controls in the mini player.
    if not (menu and (small or h<490)) then
        local title = mp.get_property("options/title","")
        local name, episode = title:match("^(.*) · (Episode %d+)$")
        local tx=small and 59 or (w<950 and 72 or 84)
        icon(small and left or left-2,top,"Back",function() action("back") end)
        local heading=video_heading or name or title
        episode=video_subtitle or episode
        local limit=(small and edge-(mini and 2 or 1)*gap or w-113)-28
        if has_episodes and can_control then
            local x=limit-21
            icon(x,top,"Episodes",open_episodes)
            limit=x-24
        end
        if options.private=="true" then
            local x=limit-14
            limit=limit-36
            a:new_event()
            a:append(string.format("{\\an7\\pos(%.1f,%.1f)\\bord0.8\\shad0\\3c&HFFB463&\\1a&HFF&\\3a&H%02X&\\p1}",x-10,top-9,fade()))
            a:append("m 4 9 l 16 9 16 18 4 18 4 9 m 7 9 l 7 6 b 7 2 13 2 13 6 l 13 9 13 6 b 13 2 7 2 7 6 l 7 9{\\p0}")
        end
        text(tx,episode and top-12 or top,shorten(heading,math.max(8,math.floor((limit-tx)/8))),15.5,4,"Segoe UI Bold",nil,limit)
        if episode then text(tx,top+13,shorten(episode,math.max(8,math.floor((limit-tx)/6))),13,4,nil,"CDD4D0",limit) end
        if mini then icon(edge-2*gap,top,"Pin on top",function() action("pin") end) end
        icon(small and edge-gap or w-113,top,"Mini player",function() action("mini") end)
        icon(small and edge or w-57,top,"Fullscreen",function() action("fullscreen") end)
    end
    local x1,x2,y=pad+57,w-pad-67,timeline_y
    -- Keep the whole 12px thumb inside the track, including at both endpoints.
    local function slider_fraction(x,start,width)
        return math.max(0,math.min(1,(x-start-6)/math.max(1,width-12)))
    end
    local function thumb(start,width,y,value,colour)
        local x=start+(width-12)*value
        round(x,y-6,x+12,y+6,6,colour)
    end
    local fraction = math.max(0,math.min(1,pos/math.max(total,1)))
    local has_chapters=mp.get_property_number("chapters",0)>0
    local over_time=has_chapters and not menu and mx>=pad-6 and mx<x1-4 and math.abs(my-y)<14
    text(pad,y,time_text(pos),13,4,"Segoe UI Semibold",over_time and "E1C0D8" or "F2EBEE")
    if has_chapters then
        if over_time then tooltip(pad+36,y-35,47,"Chapters") end
        hit(pad-6,y-14,x1-4,y+14,function() tools.open("chapters") end,false,"Chapters")
    end
    if total>0 then
        local label,tip=time_text(total),"Duration"
        if session.clock~=0 then
            local left=math.max(0,(total-pos)/math.max(.01,mp.get_property_number("speed",1)))
            if session.clock==1 then
                label,tip="−"..time_text(math.ceil(left)),"Time left"
            else
                label,tip=os.date("%H:%M",os.time()+math.floor(left+.5)),"Finishes at"
            end
        end
        x2=x2-math.max(0,#label-8)*6-(session.clock==2 and 9 or 0)
        local over=mx>=x2+9 and mx<=w-pad+5 and math.abs(my-y)<15 and not menu
        local color=over and "E1C0D8" or "F2EBEE"
        if session.clock==2 then
            round(x2+15,y-6,x2+27,y+6,6,color)
            round(x2+16,y-5,x2+26,y+5,5,"241D1E")
            rect(x2+20,y-3,x2+21,y+1,color)
            rect(x2+20,y,x2+24,y+1,color)
        end
        text(x2+(session.clock==2 and 33 or 16),y,label,13,4,"Segoe UI Semibold",color)
        if over then tooltip(w-pad-23,y-35,52,tip) end
        hit(x2+9,y-15,w-pad+5,y+15,function()
            session.clock=(session.clock+1)%3;action("clock:"..session.clock)
        end,false,tip)
    end
    rect(x1,y-2,x2,y+2,"FFFFFF",175)
    if total>0 then
        local state=mp.get_property_native("demuxer-cache-state",{})
        for _,range in ipairs(state["seekable-ranges"] or {}) do
            local start=math.max(fraction,range.start/total)
            local finish=math.min(1,range["end"]/total)
            if finish>start then rect(x1+(x2-x1)*start,y-2,x1+(x2-x1)*finish,y+2,"FFFFFF",133) end
        end
        for kind,m in pairs(segments_for_playback) do
            local colour=kind=="recap" and "5EB6E8" or kind:match("ed$") and "E89AC6" or "EFB870"
            if m.start and m.stop and m.stop>m.start then rect(x1+(x2-x1)*m.start/total,y-2,x1+(x2-x1)*m.stop/total,y+2,colour) end
        end
        -- A stationary pointer after a seek must not cover Undo with a preview.
        if session.release_x and (not returning or drag or math.abs(mx-session.release_x)>4 or math.abs(my-y)>=11) then
            session.release_x=nil
        end
        if can_control and opacity>0 and mx>=x1 and mx<=x2 and math.abs(my-y)<11 and not menu and not session.release_x then
            local sec=math.min(math.max(0,total-.1),slider_fraction(mx,x1,x2-x1)*total)
            local px=math.floor(math.max(106,math.min(w-106,mx)))
            local bucket=math.floor(sec/5)
            local ready=cache[bucket]
            if ready then preview_x=px end
            local half=ready and 100 or 32.5
            preview_covers_center=math.abs(px-w/2)<half+84
            local top=y-(ready and 160 or 52)
            shadow(px-half,top,px+half,y-19,5,2,6)
            round(px-half,top,px+half,y-19,5,"2B1F21")
            show_preview(bucket,px-96,math.floor(y-156))
            text(px,y-35,time_text(sec),13,5,"Segoe UI Semibold")
        elseif tools.panel~="chapters" then show_preview(nil) end
    else show_preview(nil) end
    rect(x1,y-2,x1+(x2-x1)*fraction,y+2,"B0D0C1")
    local function seek(x,phase)
        if total<=0 then return end
        local target=slider_fraction(x,x1,x2-x1)*total
        if phase=="up" then
            preview_time=nil
            tools.seek(target)
            if solo and tools.return_to then session.release_x=x end
        else
            preview_time=target
        end
    end
    if can_control then hit(x1,y-11,x2,y+11,seek,true) end
    thumb(x1,x2-x1,y,fraction,"B0D0C1")
    local row=h-(small and 31 or (w<950 and 36 or 41))
    icon(left,row,"Play / Pause",pause)
    if options.next=="true" then icon(left+gap,row,"Next episode",function() action("next") end) end
    local mute_x=left+gap*(options.next=="true" and 2 or 1)
    local vx=mute_x+(small and 25 or 33)
    local volume_width=small and 55 or 92
    icon(mute_x,row,"Mute",toggle_mute)
    local volume=level()
    rect(vx,row-2,vx+volume_width,row+2,"FFFFFF",175)
    thumb(vx,volume_width,row,volume_fraction(volume),"EFF7F4")
    local toast_alpha=feedback_opacity(toast,now)
    local slider_alpha=feedback_opacity(slider,now)
    local normal=opacity
    if slider_alpha>0 then
        opacity=normal*slider_alpha
        text(vx+volume_width+10,row-(small and 21 or 0),math.floor(volume).."%",12,4,"Segoe UI Semibold")
    end
    if toast_alpha>0 then
        opacity=normal*toast_alpha
        local x=w-166
        rect(x,76,x+138,128,"161B17",20)
        text(x+12,94,"Volume",12)
        text(x+126,94,math.floor(volume).."%",13,6,"Segoe UI Semibold")
        rect(x+12,113,x+126,117,"FFFFFF",175)
        local width=volume
        if not reduced_motion and now-toast.change<.1 then
            width=toast.from+(volume-toast.from)*ease((now-toast.change)/.1)
        end
        if width>0 then rect(x+12,113,x+12+volume_fraction(width)*114,117,"B0D0C1") end
    end
    opacity=normal
    if timer and not reduced_motion and ((toast_alpha>0 and (toast_alpha<1 or now-toast.change<.1))
        or (slider_alpha>0 and slider_alpha<1)) then timer.timeout=1/60 end
    local function set_volume(x)
        local f=slider_fraction(x,vx,volume_width)
        local value=f*volume_max
        if volume_max>200 then
            value=f<=.5 and f*200 or 100+(f-.5)*2*(volume_max-100)
        end
        volume_to(value,"slider")
    end
    hit(vx-4,row-14,vx+volume_width+4,row+14,set_volume,true)
    local function toggle(key) change_menu(menu~=key and key or nil) end
    if options.series=="true" and options.together~="true" then icon(edge-5*gap,row,"Change source",function() action("sources") end) end
    icon(edge,row,"Fullscreen",function() action("fullscreen") end)
    -- The four menu buttons can switch panels directly. Other clicks outside
    -- a panel dismiss it before they can reach the transport controls.
    if menu and menu~="context" then hit(0,0,w,h,function() change_menu(nil) end) end
    icon(edge-4*gap,row,"Playback speed",function() toggle("speed") end)
    icon(edge-3*gap,row,"Audio tracks",function() toggle("audio") end)
    icon(edge-2*gap,row,"Subtitles",function() toggle("sub") end)
    icon(edge-1*gap,row,"More",function() toggle("more") end)
    if tools.prompt and tools.prompt~=true and not menu and not current and not near_end and not drag and not preview_covers_center and not loading then
        local x,y=math.floor(w/2),timeline_y-40
        local over=math.abs(mx-x)<66 and math.abs(my-y)<17
        round(x-66,y-17,x+66,y+17,6,over and "594553" or "3F2D30")
        text(x,y,"Catch me up",13,5,"Segoe UI Semibold")
        hit(x-66,y-17,x+66,y+17,tools.catchup,false,"Catch me up")
    elseif returning and not menu and not drag and not preview_covers_center then
        local x,y=math.floor(w/2),timeline_y-40
        local over=math.abs(mx-x)<79 and math.abs(my-y)<17
        round(x-79,y-17,x+79,y+17,6,over and "594553" or "3F2D30")
        text(x,y,"Undo seek  ·  "..time_text(tools.return_to),13,5,"Segoe UI Semibold")
        hit(x-79,y-17,x+79,y+17,tools.back,false,"Undo seek")
    end
    if session.normal and not menu then
        tooltip(w/2,60,41,"2× speed")
    end
    if now<until_time then
        local label=shorten(message,math.max(8,math.floor((w-100)/8)))
        local half=math.min(w/2-10,20+#label*4)
        tooltip(w/2,mp.get_property_number("secondary-sid") and h*.46 or 103,half,label)
    end
    local function glyph(x,y,path)
        a:new_event()
        a:append(string.format("{\\an7\\pos(%.1f,%.1f)\\bord0.72\\shad0\\3c&HDACFD4&\\1a&HFF&\\3a&H%02X&\\p1}",x-9,y-9,fade()))
        a:append(path.."{\\p0}")
    end
    if menu=="context" then
        local width,step=162,31
        local height=10+#context_actions*step+(can_download and 6 or 0)
        local l=math.max(4,math.min(w-width-4,context_x))
        local t=math.max(4,math.min(h-height-4,context_y))
        local edge=l+width
        shadow(l,t,edge,t+height,6,6,16)
        round(l,t,edge,t+height,6,"524045")
        round(l+1,t+1,edge-1,t+height-1,5,"3F2D30")
        -- Outside clicks dismiss the menu without activating controls below it.
        hit(0,0,w,h,function() change_menu(nil) end)
        hit(l,t,edge,t+height,function() end)
        local top=t+5
        for i,item in ipairs(context_actions) do
            if item[2]=="download" then
                rect(l+11,top+2,edge-11,top+3,"524045")
                top=top+6
            end
            local hovered=mx>=l+5 and mx<=edge-5 and my>=top and my<top+step
            if (context_focus and i==context_index) or (not context_focus and hovered) then
                round(l+5,top,edge-5,top+step,5,"4C353B")
            end
            for _,path in ipairs(action_icons[item[2]]) do
                glyph(l+21,top+16,path)
            end
            text(l+39,top+16,item[1],13,4,nil,"F2EBEE",edge-8)
            hit(l+5,top,edge-5,top+step,function() choose_action(i) end,false,item[1])
            top=top+step
        end
    elseif menu then
        local right=w-(small and 12 or 38)
        local bottom=h-((small or h<450) and 91 or 120)
        local function panel(l,t,edge,tracks)
            local b=edge or bottom
            local pan=session.pan
            if pan and pan.x>=l and pan.x<right and pan.y>=t and pan.y<b then
                pan.visible=tracks or menu=="episodes" and episodes and episodes.total>visible_rows
                    or menu=="tools" and (tools.pages or 1)>1 and not tools.typing
            end
            shadow(l,t,right,b,7,6,16)
            round(l,t,right,b,7,"524045")
            round(l+1,t+1,right-1,b-1,6,"3F2D30")
            hit(l,t,right,b,function() end)
            session.gather=menu~="episodes" and menu~="tools"
        end
        local function heading(x,y,label,align)
            text(x,y,label,15,align or 4,"Segoe UI Semibold","F2EBEE")
        end
        local function button(l,t,r,b,label,run,active,center)
            local over=mx>=l and mx<r and my>=t and my<b
            if active or over then
                round(l,t,r,b,5,active and "594553" or "4C353B")
            end
            text(center and (l+r)/2 or l+11,(t+b)/2,label,13,center and 5 or 4,"Segoe UI Semibold","F2EBEE",r-4)
            hit(l,t,r,b,run,false,label)
        end
        -- Match the 31 × 18 switches in Settings, including reduced motion.
        local function switch(label,x,y,on)
            session.switches=session.switches or {}
            local target=on and 1 or 0
            local s=session.switches[label]
            if not s or reduced_motion or now-s.last>.24 then
                s={start=now-.16,target=target,from=target,value=target}
                session.switches[label]=s
            elseif target~=s.target then
                s.start,s.target,s.from=now,target,s.value
            end
            s.last=now
            local t=math.min(1,(now-s.start)/.16)
            s.value=s.from+(s.target-s.from)*ease(t)
            if t<1 and timer then timer.timeout=1/60 end
            round(x-31,y-9,x,y+9,9,"524045")
            round(x-30,y-8,x-1,y+8,8,"2A201C")
            round(x-31,y-9,x,y+9,9,"C8A2B5",255*(1-s.value))
            local cx=x-22+13*s.value
            round(cx-6,y-6,cx+6,y+6,6,s.value>.5 and "2E2024" or "D0BDC9")
        end
        local function number_field(key,l,y,r,half,value,label,min,max,decimals,apply,joined)
            local over=mx>=l and mx<r and math.abs(my-y)<half
            local field=numeric and numeric.key==key and numeric
            local cx=(l+r)/2
            if not joined then
                round(l,y-half,r,y+half,4,"524045")
                round(l+1,y-half+1,r-1,y+half-1,3,"302520")
            end
            if over and not field then round(l+2,y-half+2,r-2,y+half-2,3,"4C353B") end
            if field then
                field.hover=over
                local raw=field.raw
                if field.replace then
                    local h=math.min(10,half-2)
                    round(l+3,y-h,r-3,y+h,3,"634B58")
                    text(cx,y,raw,14,5,"Consolas")
                else
                    -- Use a monospaced face while editing so the caret follows each digit.
                    local caret=cx+(field.cursor-#raw/2)*8
                    text(caret-1,y,raw:sub(1,field.cursor),14,6,"Consolas")
                    text(caret+1,y,raw:sub(field.cursor+1),14,4,"Consolas")
                    rect(caret,y-8,caret+1,y+8,"F2EBEE")
                end
            else
                text(cx,y,label,joined and 13 or 14,5,"Segoe UI Semibold","F2EBEE")
            end
            hit(l,y-half,r,y+half,function()
                if field then field.replace=true;return end
                local raw=string.format("%g",value)
                numeric={key=key,original=value,min=min,max=max,decimals=decimals,
                    apply=apply,raw=raw,cursor=#raw,replace=true}
            end,false,key.." "..label)
        end
        local function stepper(l,y,r,half,item)
            local side=math.max(16,math.min(32,math.floor((r-l-62)/2)))
            round(l,y-half,r,y+half,4,"524045")
            round(l+1,y-half+1,r-1,y+half-1,3,"302520")
            local function button_side(d)
                local left=d<0 and l or r-side
                local cx=math.floor(left+side/2)
                local enabled=not item.min or (d<0 and item.value>item.min) or (d>0 and item.value<item.max)
                local over=enabled and mx>=left and mx<left+side and math.abs(my-y)<half
                if over then round(left+2,y-half+2,left+side-2,y+half-2,3,"4C353B") end
                if item.swatch then
                    tools.draw_icon({glyph=glyph},d<0 and "previous" or "next",cx,y)
                else
                    local ink=over and "F2EBEE" or "D0BDC9"
                    local alpha=enabled and 0 or 166
                    rect(cx-4.5,y-.5,cx+4.5,y+.5,ink,alpha)
                    if d>0 then rect(cx-.5,y-4.5,cx+.5,y+4.5,ink,alpha) end
                end
                if enabled then
                    local action=item.swatch and (d<0 and "Previous " or "Next ") or (d<0 and "Decrease " or "Increase ")
                    hit(left,y-half,left+side,y+half,function() item.run(d) end,false,action..item.title)
                end
            end
            button_side(-1)
            button_side(1)
            local cx=(l+r)/2
            if item.swatch then
                round(cx-35,y-7,cx-21,y+7,7,"948C94")
                round(cx-34,y-6,cx-22,y+6,6,item.swatch)
                text(cx-14,y,item.extra,13,4,nil,"F2EBEE")
            elseif item.key then
                number_field(item.key,l+side,y,r-side,half,item.value,item.extra,
                    item.min,item.max,item.decimals,item.apply,true)
                if numeric and numeric.key==item.key and numeric.error then
                    return item.min.." to "..item.max..(item.key=="delay" and " s" or "%")
                end
            else
                text(cx,y,item.extra,13,5,"Segoe UI Semibold","F2EBEE")
            end
        end
        if menu=="tools" then
            tools.draw({w=w,h=h,mx=mx,my=my,right=right,bottom=bottom,pos=pos,total=total,switch=switch,
                rect=rect,round=round,text=text,heading=heading,hit=hit,button=button,panel=panel,preview=show_preview,glyph=glyph,stepper=stepper})
        elseif menu=="episodes" then
            local l=math.max(12,right-456)
            local top=small and 8 or 76
            local row_h=session.queue and 51 or 60
            local capacity=math.max(1,math.min(12,math.floor((bottom-top-98)/row_h)))
            if visible_rows~=capacity then
                visible_rows=capacity
                if not session.queue then request_episodes(episodes and episodes.start or 0) end
            end
            local count=episodes and math.min(visible_rows,#episodes.rows) or 1
            if episodes and session.row and count>0 then
                session.row=math.min(episodes.start+count-1,math.max(episodes.start,session.row))
            end
            clear_stills((not session.queue and episodes) and count or 0)
            local compact_queue=session.queue and episodes and episodes.total<=count
            bottom=top+(compact_queue and (count==0 and 126 or 59+count*row_h) or 98+math.max(1,count)*row_h)
            panel(l,top)
            if personal then
                for i,title in ipairs({"Episodes","Queue"}) do
                    local x=l+(i==1 and 18 or 106)
                    local selected=(i==2)==session.queue
                    local width=i==1 and 62 or 46
                    local hover=mx>=x-7 and mx<x+width+7 and my>=top and my<top+45
                    text(x,top+24,title,14,4,"Segoe UI Semibold",(selected or hover) and "F2EBEE" or "D0BDC9")
                    if selected then rect(x,top+43,x+width,top+45,"D7B6CC") end
                    if not selected then hit(x-7,top,x+width+7,top+45,function() session.select_tab(i==2) end) end
                end
            else
                heading(l+18,top+24,"Episodes")
            end
            local label=jump_digits~="" and ("Go to "..jump_digits.."   Enter") or "Type a number to jump"
            if session.queue then
                label=episodes and episodes.total>0 and (episodes.total..(episodes.total==1 and " video" or " videos")) or ""
            end
            if right-l>330 or session.queue or jump_digits~="" then text(right-16,top+24,label,12,6,nil,"D0BDC9") end
            rect(l+16,top+45,right-16,top+46,"524045")
            if not episodes then
                text(l+20,top+66,"Loading",13)
            else
                if count==0 then
                    if session.focus then session.announce("Your queue is empty") end
                    text(l+18,top+74,"Your queue is empty.",14,4,"Segoe UI Semibold")
                    local hint=episodes.add and "Use + beside an episode to add it." or "Right-click an episode or film to add it."
                    text(l+18,top+99,hint,13,4,nil,"D0BDC9",right-11)
                    publish();return
                end
                local queue_tip
                for i=1,count do
                    local item=episodes.rows[i]
                    local focus=session.focus and session.row==episodes.start+i-1
                    if focus and session.col==0 then
                        session.announce(session.queue and (item[1].." "..item[2]) or ("Episode "..item[1].." "..(item[2] or "").." "..(item[3] or "")))
                    end
                    if session.queue then
                        local index=episodes.start+i-2
                        local y=top+49+(i-1)*row_h
                        local over=mx>=l+7 and mx<right-106 and my>=y and my<y+row_h-2
                        if over or focus and session.col==0 then round(l+7,y,right-106,y+row_h-2,4,"4C353B") end
                        text(l+17,y+24,string.format("%02d",index+1),12,4,"Segoe UI Semibold","D0BDC9")
                        local edge=right-112
                        if item.width~=edge-l-51 then
                            item.width=edge-l-51
                            item.title=fit_row(item[1],item.width,13)
                            item.detail=fit_row(item[2],item.width,12)
                        end
                        text(l+51,y+14,item.title,13,4,"Segoe UI Semibold","F2EBEE",edge)
                        text(l+51,y+34,item.detail,12,4,nil,"D0BDC9",edge)
                        hit(l+7,y,right-106,y+row_h-2,function() select_episode(index+1) end)
                        local function edit(offset,name,label,shape,enabled)
                            local x=right-offset
                            if enabled then
                                local focused=focus and session.col==name
                                if focused then session.announce(label) end
                                if focused or mx>=x-14 and mx<x+14 and my>=y+9 and my<y+39 then
                                    round(x-14,y+9,x+14,y+39,5,"4C353B")
                                    queue_tip={x,y-13,label}
                                end
                                local cmd="queue:"..name..":"..episodes.revision..":"..index
                                hit(x-14,y+9,x+14,y+39,function() action(cmd) end)
                            end
                            a:new_event()
                            a:append(string.format("{\\an7\\pos(%d,%d)\\bord0\\shad0\\1c&H%s&\\1a&H%02X&\\p1}",x-7,y+17,enabled and "F2EBEE" or "80747B",fade()))
                            a:append(shape.."{\\p0}")
                        end
                        edit(86,"up","Move up","m 1 8 l 7 2 13 8 12 9 8 5 8 13 6 13 6 5 2 9",index>0)
                        edit(55,"down","Move down","m 1 6 l 2 5 6 9 6 1 8 1 8 9 12 5 13 6 7 12",index+1<episodes.total)
                        edit(24,"remove","Remove","m 2 3 l 3 2 7 6 11 2 12 3 8 7 12 11 11 12 7 8 3 12 2 11 6 7",true)
                    else
                        local n,title,status=item[1],item[2],item[3]
                        local y=top+49+(i-1)*row_h
                        local cy=y+29
                        local add=episodes.add and status~="Playing" and status~="Upcoming"
                        local r=right-(add and 36 or 0)
                        local over=mx>=l+7 and mx<r-7 and my>=y and my<y+row_h-2
                        local ink=status=="Upcoming" and "998892" or "F2EBEE"
                        if status=="Playing" or over or focus and session.col==0 then
                            round(l+7,y,r-7,y+row_h-2,4,focus and session.col==0 and "684F5B" or status=="Playing" and "594553" or "4C353B")
                        end
                        local x=l+17
                        local image=not episodes["local"] and r-l>=254
                        episode_still(i,image and item[5],x,y+6)
                        if image then
                            if not stills[i] then
                                round(x,y+6,x+80,y+51,4,"2B1F21")
                                text(x+40,cy,string.format("%02d",n),13,5,"Segoe UI Semibold","D0BDC9")
                            end
                            x=x+92
                        end
                        local edge=r-16
                        local detail=(episodes["local"] and "File " or "Episode ")..n
                        if status~="" then detail=detail.."  ·  "..status end
                        local colour=status=="Playing" and "B0D0C1" or "D0BDC9"
                        if title~="" then
                            if item.width~=edge-x then
                                item.width=edge-x
                                item.title,item.second=episode_title(title,item.width)
                            end
                            text(x,cy-(item.second and 17 or 10),item.title,13,4,"Segoe UI Semibold",ink,edge)
                            if item.second then text(x,cy-1,item.second,13,4,"Segoe UI Semibold",ink,edge) end
                            text(x,cy+(item.second and 16 or 10),detail,12,4,nil,colour,edge)
                        else
                            text(x,cy,detail,13,4,"Segoe UI Semibold",status=="Playing" and colour or ink,edge)
                        end
                        if status~="Upcoming" then hit(l+7,y,r-7,y+row_h-2,function() select_episode(n) end) end
                        if add then
                            if item[4] then
                                text(right-22,cy,"✓",15,5,"Segoe UI Symbol","B0D0C1")
                            else
                                local active=focus and session.col=="add"
                                if active then session.announce("Add to queue") end
                                button(right-38,cy-15,right-7,cy+15,"+",function() action("queue:add:"..n) end,active,true)
                            end
                        end
                    end
                end
                local first=episodes.start
                if first>1 then button(l+8,bottom-41,l+94,bottom-8,"Previous",function() page_episodes(-visible_rows) end,false,true) end
                if first+count<=episodes.total then button(right-87,bottom-41,right-8,bottom-8,"Next",function() page_episodes(visible_rows) end,false,true) end
                if not compact_queue then text((l+right)/2,bottom-25,first.."–"..(first+count-1).." of "..episodes.total,12,5,nil,"D0BDC9") end
                if queue_tip then tooltip(queue_tip[1],queue_tip[2],49,queue_tip[3]) end
            end
        elseif menu=="wrong" then
            local l=math.max(12,right-344)
            local top=math.max(6,bottom-148)
            panel(l,top)
            heading(l+18,top+25,"Wrong episode?")
            text(l+18,top+54,"Exclude this source for this episode and look",13,4,nil,"D0BDC9")
            text(l+18,top+73,"for another. This stays in your profile.",13,4,nil,"D0BDC9")
            button(l+8,bottom-49,l+98,bottom-9,"Cancel",function() change_menu("source-options") end,false,true)
            button(right-198,bottom-49,right-9,bottom-9,"Exclude and change",function() change_menu(nil); action("wrong") end,true,true)
        elseif menu=="speed" then
            local slider=options.speed_slider=="true"
            local height=slider and 158 or 118
            local l,top=math.max(12,right-420),math.max(8,bottom-height)
            local scale=(bottom-top)/height
            local value=preview_speed or mp.get_property_number("speed",1)
            local limit=options.together=="true" and 4 or 100
            local left,end_x=l+18,right-18
            local y=top+34*scale
            panel(l,top)
            heading(left,y,"Playback speed")
            if numeric or options.together=="true" then
                text(end_x-100,y,"0.25 to "..limit.."×",13,6,nil,numeric and numeric.error and "ACADFF" or "C8B1BB")
            end
            number_field("speed",end_x-86,y,end_x,17*scale,value,string.format("%g×",value),.25,limit,4,speed)
            if slider then
                local track=top+79*scale
                local dx=end_x-left-12
                round(left,track-2,end_x,track+2,2,"FFFFFF",175)
                local cx=left+6+math.max(0,math.min(1,(value-.25)/3.75))*dx
                round(left,track-2,cx,track+2,2,"B0D0C1")
                round(cx-6,track-6,cx+6,track+6,6,"B0D0C1")
                hit(left-6,track-13,end_x+6,track+13,function(x,phase)
                    local rate=math.max(.25,math.min(4,.25+math.floor((x-left-6)/dx*75+.5)/20))
                    if options.together=="true" and phase~="up" then preview_speed=rate
                    else preview_speed=nil;speed(rate) end
                end,true)
            end
            local step=(end_x-left+4)/#speed_presets
            for i,n in ipairs(speed_presets) do
                local x=left+(i-1)*step
                button(x,bottom-52*scale,x+step-4,bottom-18*scale,n.."×",function() speed(n) end,math.abs(value-n)<.001,true)
            end
        elseif menu=="sleep" then
            local l=math.max(12,right-284)
            local breaks=solo and options.series=="true"
            local height=breaks and 262 or 225
            local top=math.max(8,bottom-height)
            local scale=(bottom-top)/height
            local function y(v) return top+v*scale end
            panel(l,top)
            if session.parent=="more" then
                if mx>=l+6 and mx<l+42 and my>=y(5) and my<y(45) then
                    round(l+6,y(5),l+42,y(45),5,"4C353B")
                end
                tools.draw_icon({glyph=glyph},"previous",l+23,y(26))
                hit(l+5,y(4),right-5,y(46),function() change_menu("more") end,false,"Back")
            end
            heading(l+(session.parent=="more" and 44 or 18),y(27),"Sleep timer")
            if session.sleep=="minutes" then
                text(right-18,y(27),time_text(math.ceil(session.deadline-now)),13,6,"Segoe UI Semibold","DACFD4")
            end
            local function choose(code)
                return function() change_menu(nil);action("sleep:"..code) end
            end
            local width=(right-l-32)/3
            for i,minutes in ipairs({"15","30","60"}) do
                local x=l+16+(i-1)*width
                round(x+2,y(51),x+width-2,y(85),4,"49353A")
                button(x+2,y(51),x+width-2,y(85),minutes.." min",choose(minutes),false,true)
            end
            button(l+7,y(94),right-7,y(129),"After this episode",choose("end"),session.sleep=="end")
            if options.next=="true" then
                button(l+7,y(131),right-7,y(166),"After the next episode",choose("next"),session.sleep=="next")
            else
                text(l+18,y(148),"After the next episode",13,4,nil,"A5989F")
            end
            if breaks then
                button(l+7,y(168),right-7,y(203),"Stop at a break",function() tools.open("stop") end,session.sleep=="break")
                tools.draw_icon({glyph=glyph},"next",right-21,y(185))
            end
            rect(l+17,y(height-51),right-17,y(height-51)+1,"524045")
            button(l+7,y(height-43),right-7,y(height-8),"Off",choose("off"),session.sleep=="off")
        elseif menu=="more" or menu=="source-options" then
            local sources=menu=="source-options"
            local choices={}
            local function item(label,icon,run,group,arrow,value)
                local fn=run
                if type(run)=="string" then fn=function() change_menu(nil);action(run) end end
                choices[#choices+1]={label=label,icon=icon,run=fn,group=group,arrow=arrow,value=value}
            end
            if sources then
                item("Edit skip times","timing",function() open_editor(pos,total) end,1,true)
                if can_report then item("Report wrong episode","flag",function() change_menu("wrong") end,1,true) end
                item("Copy magnet link","link","magnet",2)
                item("Stream details","stats",function() change_menu("details") end,2,true)
            else
                item("Playback tools","controls",function() tools.open("tools") end,1,true)
                if can_download then item("Cast and themes","cast",function() tools.open("cast") end,1,true) end
                if solo then
                    local status=session.sleep=="minutes" and time_text(math.ceil(session.deadline-now))
                        or session.sleep=="end" and "This episode" or session.sleep=="next" and "Next episode" or session.sleep=="break" and "At a break" or nil
                    item("Sleep timer","stop",function() change_menu("sleep") end,1,true,status)
                end
                if options.private~="true" then item("Save this moment","save","bookmark",2) end
                item("Copy screenshot","screenshot","copy-screenshot",2)
                if can_download then item("Download video","download","download",2) end
                if undo and can_control then item("Undo skip","back",function() change_menu(nil);jump(undo);undo=nil end,3) end
                if torrent then
                    item("Source options","stats",function() change_menu("source-options") end,3,true)
                else
                    item("Load subtitle file","file","subtitle",3)
                end
            end
            -- Keep every command accessible in the mini player without
            -- shrinking the hit targets to the height of the text.
            local header=sources and 40 or 0
            local available=bottom-header-((not small and h>=490) and 90 or 22)
            local columns=not sources and available<#choices*30 and 2 or 1
            session.more_columns=columns
            local rows=math.ceil(#choices/columns)
            local step=math.min(37,math.floor(available/rows))
            local l=math.max(10,right-246*columns)
            local top=bottom-14-rows*step-header
            local width=(right-l)/columns
            local v={glyph=glyph}
            panel(l,top)
            if sources then
                if mx>=l+6 and mx<l+42 and my>=top+4 and my<top+40 then
                    round(l+6,top+4,l+42,top+40,5,"4C353B")
                end
                tools.draw_icon(v,"previous",l+23,top+22)
                heading(l+44,top+22,"Source options")
                hit(l+5,top+4,right-5,top+41,function() change_menu("more") end,false,"Back")
                rect(l+15,top+43,right-15,top+44,"524045")
            end
            if columns==2 then rect(l+width,top+11,l+width+1,bottom-11,"524045") end
            for i,c in ipairs(choices) do
                local col=math.floor((i-1)/rows)
                local left=l+col*width
                local edge=left+width
                local y=top+header+7+(i-1)%rows*step
                local cy=y+step/2
                if columns==1 and i>1 and choices[i-1].group~=c.group then
                    rect(left+15,y,edge-15,y+1,"524045")
                end
                if mx>=left+6 and mx<edge-6 and my>=y and my<y+step then
                    round(left+6,y+1,edge-6,y+step-1,5,"4C353B")
                end
                hit(left+6,y,edge-6,y+step,c.run,false,c.label..(c.value and " "..c.value or ""))
                if action_icons[c.icon] then
                    for _,p in ipairs(action_icons[c.icon]) do glyph(left+24,cy,p) end
                else tools.draw_icon(v,c.icon,left+24,cy) end
                if c.arrow then
                    tools.draw_icon(v,"next",edge-20,cy)
                    edge=edge-20
                end
                if c.value then text(edge-17,cy,c.value,13,6,nil,"D0BDC9") end
                text(left+46,cy,c.label,13,4,nil,"F2EBEE",edge-12)
            end
        elseif menu=="details" then
            local l=math.max(12,right-356)
            local top=math.max(8,bottom-216)
            local scale=(bottom-top)/216
            panel(l,top)
            if mx>=l+6 and mx<l+42 and my>=top+5 and my<top+41 then
                round(l+6,top+5,l+42,top+41,5,"4C353B")
            end
            tools.draw_icon({glyph=glyph},"previous",l+23,top+23)
            heading(l+44,top+23,"Stream details")
            hit(l+5,top+4,right-5,top+42,function() change_menu("source-options") end,false,"Back")
            rect(l+15,top+45,right-15,top+46,"524045")
            if not stats or not next(stats) then
                text((l+right)/2,top+131*scale,"Waiting for stream data",13,5,nil,"C8B1BB")
            else
                local offset=74
                local function stat(label,value)
                    if value==nil or value=="" then return end
                    local y=top+offset*scale
                    text(l+18,y,label,13,4,nil,"C8B1BB")
                    text(right-18,y,tostring(value),13,6,nil,"F2EBEE")
                    offset=offset+30
                end
                stat("Peers",stats.peers)
                stat("Download speed",stats.speed)
                if stats.bytes and stats.total and stats.total>0 then
                    stat("Downloaded",string.format("%.2f%%",math.min(1,stats.bytes/stats.total)*100))
                end
                if stats.name and stats.name~="" then
                    text(l+18,top+offset*scale,"Source",13,4,nil,"C8B1BB")
                    local line,rest=episode_title(stats.name,right-l-36)
                    text(l+18,top+(offset+19)*scale,line,13,4,nil,"F2EBEE",right-15)
                    if rest then text(l+18,top+(offset+38)*scale,rest,13,4,nil,"F2EBEE",right-15) end
                end
            end
        elseif menu=="audio" or menu=="sub" then
            local subtitles=menu=="sub"
            local prop=subtitles and "sid" or "aid"
            local items={}
            if subtitles then table.insert(items,{id="no",title="Off",selected=mp.get_property(prop)=="no"}) end
            for _,t in ipairs(mp.get_property_native("track-list",{})) do
                if t.type==menu then table.insert(items,t) end
            end
            if #items==(subtitles and 1 or 0) then
                numeric=nil
                local l=math.max(12,right-258)
                local top=math.max(8,bottom-(subtitles and 123 or 82))
                panel(l,top)
                heading(l+18,top+25,subtitles and "Subtitles" or "Audio tracks")
                if subtitles then button(right-123,top+9,right-9,top+41,solo and "Replay last line" or "Recent lines",session.replay,false,true) end
                text(l+18,top+54,subtitles and "No subtitles available." or "No audio tracks available.",13,4,nil,"C8B1BB")
                if subtitles then
                    rect(l+16,bottom-49,right-16,bottom-48,"524045")
                    button(l+7,bottom-43,right-7,bottom-7,"Load subtitle file",function()
                        change_menu(nil);action("subtitle")
                    end)
                end
                publish();return
            end
            local step=subtitles and 42 or 49
            local max_height=math.min(bottom-8,math.max(236,h*.65))
            local count=math.min(#items,math.max(1,math.floor((max_height-72)/step)))
            local pages=#items>count
            if pages then count=math.max(1,count-1) end
            scroll=math.max(0,math.min(scroll,#items-count))
            local l=math.max(12,right-(subtitles and 460 or 360))
            local height=math.min(max_height,math.max(subtitles and 236 or 0,(subtitles and 72 or 65)+step*math.max(1,count)+(pages and 36 or 0)))
            local top=bottom-height
            local left=l+18
            panel(l,top,nil,pages)
            if subtitles then
                local mid=l+math.min(187,math.floor((right-l)*.46))
                rect(mid,top+18,mid+1,bottom-18,"524045")
                local compact=height<210
                local footer=compact and 31 or 43
                local row=math.min(70,math.floor((height-footer-2)/3))
                local half=math.min(16,math.floor((row-20)/2))
                local function subtitle(i,key,property,default)
                    local current=mp.get_property_number(property,default)
                    local item=tools.subtitle_control(key,current,function(actual,n)
                        if mp.set_property_number(property,actual) then action("sub-adjust:"..key..":"..n) end
                    end)
                    local y=top+row*i+math.floor((row-2*half)*(compact and .45 or .6))
                    local cy=y+half+(compact and 10 or 12)
                    local invalid=stepper(left,cy,mid-16,half,item)
                    text(left,y,invalid or item.title,13,4,"Segoe UI Semibold",invalid and "ACADFF" or "F2EBEE",mid-6)
                end
                subtitle(0,"size","sub-scale",1)
                subtitle(1,"position","sub-pos",95)
                subtitle(2,"delay","sub-delay",0)
                button(l+8,bottom-footer,mid-8,bottom-(compact and 4 or 8),"Subtitle tools  ›",function() tools.open("subtools") end,false,true)
                left=mid+17
            end
            if not subtitles or right-left>=198 then
                heading(left,top+29,subtitles and "Subtitles" or "Audio tracks")
            end
            if subtitles then
                button(math.max(left,right-132),top+12,right-13,top+47,solo and "Replay last line" or "Recent lines",session.replay,false,true)
            elseif right-left>238 then
                if mx>=right-141 and mx<right-8 and my>=top+10 and my<top+46 then
                    round(right-141,top+10,right-8,top+46,5,"4C353B")
                end
                text(right-132,top+28,"Night mode",13,4,nil,"F2EBEE")
                switch("Night mode",right-18,top+28,tools.night)
                hit(right-141,top+10,right-8,top+46,tools.toggle_night,false,tools.night and "Night mode on" or "Night mode off")
            end
            for i=1,count do
                local t=items[scroll+i]
                local y=top+(subtitles and 60 or 52)+(i-1)*step
                local name=shorten(track_name(t,subtitles),math.max(5,math.floor((right-left-34)/8)))
                button(left,y,right-18,y+step-6,name,function()
                    select_track(t,scroll+i-(subtitles and 1 or 0),subtitles)
                end,t.selected)
            end
            if pages then
                local center=(left+right-18)/2
                button(left,bottom-45,center-2,bottom-12,"Previous",function() scroll=scroll-count end)
                button(center+2,bottom-45,right-18,bottom-12,"Next",function() scroll=scroll+count end)
            end
        end
    end
    prompts()
    publish()
end
mp.register_script_message("nen-pointer",function(phase,nx,ny)
    if phase=="cancel-scroll" then
        if session.pan then session.pan=nil;render() end
        return
    end
    local w,h=mp.get_osd_size()
    if not w or w<2 or h<2 then return end
    pointer_x,pointer_y=tonumber(nx),tonumber(ny)
    local x,y=pointer_x*w,pointer_y*h
    activity=mp.get_time()
    if session.pan then
        local pan=session.pan
        pan.dy=y-pan.y
        pan.moved=pan.moved or math.abs(pan.dy)>8
        if phase~="move" then
            if phase~="middle-up" or pan.moved then session.pan=nil end
            render();return
        end
    elseif phase=="middle-down" then
        if menu and not drag and not numeric then
            session.focus,tools.keyboard=false,false
            session.pan={x=x,y=y,dy=0,time=activity,amount=0}
            render()
        end
        return
    elseif phase=="middle-up" then return end
    -- Coalesce high-frequency pointer movement into one draw per frame.
    -- Button transitions and drag endpoints must always run immediately.
    if phase=="move" or phase=="down" or phase=="context" then
        session.focus,tools.keyboard,context_focus=false,false,false
        session.announce(nil)
    end
    if phase=="move" and not drag and opacity==1 and activity-last<1/60 then return end
    if phase=="down" or phase=="context" or phase=="double" then action("focus-video") end
    if phase=="double" then
        if not menu and y>80 and y<h-100 then action("fullscreen") end
        return
    elseif phase=="context" then
        if menu=="markers" then return end
        context_x,context_y=x,y
        context_index,context_focus=1,false
        change_menu("context")
    elseif phase=="down" then
        render()
        if numeric and not numeric.hover then
            finish_number(true)
            render()
        end
        for i=#buttons,1,-1 do
            local b=buttons[i]
            if x>=b.x and y>=b.y and x<=b.x2 and y<=b.y2 then
                if b.drag then drag=b.run end
                b.run(x,phase);render();return
            end
        end
        if menu then change_menu(nil) elseif y>80 and y<h-100 then pause() end
    elseif drag then
        drag(x,phase)
        if phase=="up" then drag=nil end
    end
    render()
end)
local function close_panel()
    if menu=="tools" then tools.key("escape")
    elseif numeric then numeric=nil
    elseif menu=="details" or menu=="wrong" then change_menu("source-options")
    elseif menu=="source-options" or menu=="sleep" and session.parent=="more" then change_menu("more")
    else change_menu(nil) end
end
local function cancel_scrub()
    if not drag or not preview_time then return false end
    preview_time,drag=nil,nil
    render()
    return true
end
mp.add_forced_key_binding("ESC","nen-back",function()
    if session.pan then session.pan=nil;render();return end
    if cancel_scrub() then return end
    if menu then close_panel() else action("back") end
end)
mp.add_forced_key_binding("f","nen-full",function() action("fullscreen") end)
mp.add_forced_key_binding("F11","nen-full-alt",function() action("fullscreen") end)
function session.episode_key(key)
    activity=mp.get_time()
    if key=="escape" or key=="episodes" then change_menu(nil);return end
    if (key=="tab" or key=="backtab") and personal then
        session.focus=true
        session.select_tab(not session.queue)
        return
    end
    if key=="wheel-up" or key=="wheel-down" then
        session.focus=false;page_episodes(key=="wheel-up" and -3 or 3);return
    end
    if key=="backspace" then jump_digits=jump_digits:sub(1,-2);return end
    if not session.queue and key:match("^%d$") and #jump_digits<6 then jump_digits=jump_digits..key;return end
    if not episodes or episodes.total==0 then return end
    local pos=session.row or episodes.start
    local item=episodes.rows[pos-episodes.start+1]
    local action_key=key=="enter" or key=="pause"
    if key=="enter" and tonumber(jump_digits) then select_episode(tonumber(jump_digits));return end
    if not item then return end
    local column={0}
    if session.queue then
        if pos>1 then table.insert(column,"up") end
        if pos<episodes.total then table.insert(column,"down") end
        table.insert(column,"remove")
    elseif episodes.add and not item[4] and item[3]~="Playing" and item[3]~="Upcoming" then
        table.insert(column,"add")
    end
    if key=="left" or key=="right" then
        for i,v in ipairs(column) do
            if session.col==v then session.col=column[(i-1+(key=="left" and -1 or 1))%#column+1];break end
        end
    elseif action_key then
        if session.col=="add" then action("queue:add:"..item[1]);session.col=0
        elseif session.queue and session.col~=0 then
            action("queue:"..session.col..":"..episodes.revision..":"..(pos-1))
            session.row=pos+(session.col=="up" and -1 or session.col=="down" and 1 or 0)
            session.col=0
        elseif session.queue or item[3]~="Upcoming" then select_episode(pos) end
        return
    else
        session.col=0
        if key=="up" then pos=pos-1
        elseif key=="down" then pos=pos+1
        elseif key=="home" then pos=1
        elseif key=="end" then pos=episodes.total
        elseif key=="pageup" then pos=pos-visible_rows
        elseif key=="pagedown" then pos=pos+visible_rows
        else return end
        local desired=math.max(1,math.min(episodes.total,pos))
        if desired<episodes.start or desired>=episodes.start+visible_rows then
            session.wanted=desired
            local start=desired<episodes.start and desired or desired-visible_rows+1
            page_episodes(start-episodes.start)
        else session.row=desired end
    end
    session.focus,jump_digits=true,""
end

function session.navigate(key)
    if not menu and key~="tab" and key~="backtab" and not session.focus then return false end
    if not menu and key=="escape" then session.focus=false;session.announce(nil);return true end
    local n=#session.nav
    if key=="enter" or key=="pause" then
        if not session.focus and not menu then return false end
        local b=session.nav[session.focus and session.index or 1]
        if b then b.run((b.x+b.x2)/2,"down") end
        return true
    end
    local forward=key=="tab" or key=="down" or key=="right"
    local back=key=="backtab" or key=="up" or key=="left"
    if not forward and not back and key~="home" and key~="end" and key~="pageup" and key~="pagedown" then return false end
    if not session.focus or key=="home" or key=="end" then session.index=(back or key=="end") and math.max(1,n) or 1
    elseif menu=="more" and session.more_columns==2 and n>1 and (key=="down" or key=="up") then
        local col=(session.index-1)%2
        local row=math.floor((session.index-1)/2)
        local count=math.ceil((n-col)/2)
        session.index=(row+(forward and 1 or -1))%count*2+col+1
    elseif n>0 then
        if key=="pageup" or key=="pagedown" then
            local name=key=="pageup" and "Previous" or "Next"
            for _,b in ipairs(session.nav) do if b.label==name then b.run();break end end
        else session.index=(session.index-1+(forward and 1 or -1))%n+1 end
    end
    session.focus=true
    return true
end

local function player_key(key,raw)
    if session.pan then
        session.pan=nil
        if key=="escape" then render();return end
    end
    if key=="escape" and cancel_scrub() then return end
    if key=="backspace" and not menu and not drag and tools.return_to and mp.get_time()<tools.return_until then
        tools.back()
        render()
        return
    end
    if menu=="tools" and not numeric and key~="boost-end" then
        activity=mp.get_time();session.focus=true
        tools.key(raw and raw~="" and raw or key)
        render();return
    end
    if key=="boost-end" then session.boost(false);render();return end
    if key=="context" and not menu then
        context_x,context_y=32,80
        context_index,context_focus=1,true
        change_menu("context")
        session.announce(context_actions[context_index][1])
        activity=mp.get_time();render();return
    end
    if (numeric or menu=="markers" or menu=="context" or menu=="episodes") and raw and raw~="" and key~="episodes" then key=raw end
    if menu=="episodes" then session.episode_key(key);render();return end
    if numeric then number_key(key);activity=mp.get_time();render();return end
    if menu=="markers" then edit_key(key);activity=mp.get_time();render();return end
    if menu=="context" then
        activity=mp.get_time()
        context_focus=true
        if key=="home" then context_index=1
        elseif key=="end" then context_index=#context_actions
        elseif key=="up" or key=="down" or key=="tab" or key=="backtab" then
            context_index=(context_index-1+((key=="up" or key=="backtab") and -1 or 1))%#context_actions+1
        elseif key=="enter" or key=="pause" then choose_action(context_index)
        elseif key=="escape" then change_menu(nil) end
        if menu=="context" then session.announce(context_actions[context_index][1]) end
        render();return
    end
    if session.navigate(raw and raw~="" and raw or key) then activity=mp.get_time();render();return end
    if #key==1 or key=="backspace" or key=="tab" or key=="enter" then return end
    activity=mp.get_time()
    if key=="escape" then
        if menu then close_panel() else action("escape") end
    elseif key=="pause" then pause()
    elseif key=="boost" then session.boost(true)
    elseif key=="replay" then session.replay()
    elseif key=="sleep" and solo then change_menu(menu~="sleep" and "sleep" or nil)
    elseif key=="bookmark" and options.private~="true" then change_menu(nil);action("bookmark")
    elseif key=="episodes" then open_episodes()
    elseif key=="audio" or key=="sub" or (key=="speed" and can_control) then change_menu(menu~=key and key or nil)
    elseif key=="next" and can_control and options.next=="true" then action("next")
    elseif key=="sources" and options.series=="true" and options.together~="true" then change_menu(nil);action("sources")
    elseif key=="copy-screenshot" or key=="screenshot" or key=="mini" then action(key)
    elseif key=="fullscreen" then action(key)
    elseif key=="mute" then toggle_mute()
    elseif key=="left" or key=="right" then seek_key(key=="left" and -1 or 1)
    elseif key=="up" or key=="down" then
        volume_to(level()+(key=="up" and 5 or -5),"toast")
    end
    render()
end
mp.register_script_message("nen-key",player_key)
mp.register_script_message("nen-type",function(text)
    if menu=="tools" and tools.type_text(text) then
        activity=mp.get_time()
        session.focus,tools.keyboard=true,true
        render()
    end
end)
-- Use the same interval and room permissions if the video owns focus.
mp.add_forced_key_binding("LEFT","nen-left",function() player_key("left") end,{repeatable=true})
mp.add_forced_key_binding("RIGHT","nen-right",function() player_key("right") end,{repeatable=true})
timer=mp.add_periodic_timer(.1,render)
