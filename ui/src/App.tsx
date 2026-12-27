import { useEffect, useState } from "react";
import { BevyStyle } from "bevy-react/jsx";
import { emit, on, type DayState, type LobbyView, type WheelState, type WorkState } from "./bevy";

const notices: Record<string, string> = {
  Full: "Lobby full. Try another server.",
  InProgress: "The match has already started.",
  HostOnly: "Only the host can change the mode or start.",
  Unavailable: "This is not available.",
  NotEnoughPlayers: "Not enough players to start.",
  MapPending: "The map is not ready yet.",
  Accepted: "Request accepted.",
};

function command(action: "start" | "human" | "model" | "week" | "one-day" | "again" | "leave") {
  emit("lobby.action", { action });
}

// Server readiness (Start) and this client's own assembled map are separate states.
function mapLine(state: LobbyView): string {
  if (state.map === "error") return "Map error: " + state.map_error;
  if (state.server_map === "failed") return "Server could not generate the map";
  if (state.map === "ready") return "Map ready";
  if (state.server_map === "ready" || state.map === "loading") return "Loading map...";
  return "Preparing map...";
}

const marks: Record<string, string> = { assigned: "[ ]", progress: "[>]", done: "[!]", confirmed: "[x]" };

// Stage 9: what the doppelganger may do on each day; every day adds to the last one.
const powers: Record<number, string> = {
  3: "Today: take their parcels and canisters off the shelves.",
  4: "Today: move their crates too, take vials out of unfinished trays.",
  5: "Today: sweep the vials off the table, smash a sample in the analyser, empty a flask, spill a flask of the serum.",
  6: "Today, once: hold E at a generator to cut the electricity.",
  7: "Today: strike with E. The first blow tears the suit, the second one takes them out.",
};

// Stage 6: the screen of the device on the arm (MID). Nobody else sees what it says.
function Screen({ work, day, doppelganger }: { work: WorkState; day: DayState; doppelganger: boolean }) {
  return (
    <node style={screenStyle}>
      <node style={rowStyle}>
        <text style={clockStyle}>{`Day ${day.day}  /  ${day.time}`}</text>
        <node style={pointsStyle}>
          {!doppelganger && work.quota ? <text style={stepStyle}>{`You: ${work.points} / ${work.quota}`}</text> : null}
          {day.quota ? <text style={stepStyle}>{`Team: ${day.points} / ${day.quota}`}</text> : null}
          <text style={stepStyle}>{`Fine: ${day.fine} / 100`}</text>
        </node>
      </node>
      {day.repair >= 0 ? <text style={badStyle}>{`NO ELECTRICITY: repair the generators (${day.repair}%)`}</text> : null}
      {work.torn ? <text style={badStyle}>Your suit is torn: one more blow and you are out</text> : null}
      {!doppelganger && day.day === 1 ? <text style={stepStyle}>First day: all three tasks are compulsory, 10 fine for each one missed</text> : null}
      {!doppelganger && day.day === 7 ? <text style={badStyle}>No tasks today. It hunts you: run and do not stay alone.</text> : null}
      {work.chain ? (
        <node style={taskStyle}>
          <text style={work.flasks >= 4 ? doneStyle : activeStyle}>{`THE SERUM, together: ${work.flasks} / 4`}</text>
          <text style={stepStyle}>{work.chain}</text>
        </node>
      ) : null}
      <node style={rowStyle}>
        <text style={stepStyle}>{`Your number: ${work.number}`}</text>
        <text style={stepStyle}>{`Noted number: ${work.noted || "none"}`}</text>
      </node>
      {doppelganger ? <node style={taskStyle}><text>{day.day === 7 ? "The last day. Leave nobody." : "No tasks. Blend in and get in the way."}</text><text style={stepStyle}>{powers[day.day] ?? ""}</text><text style={stepStyle}>One thing at a time, 45 s at most, then a 20 s pause.</text></node> : null}
      {work.tasks.map((task) => (
        <node key={task.title} style={taskStyle}>
          <text style={task.state === "confirmed" ? doneStyle : task.state === "assigned" ? plainStyle : activeStyle}>
            {`${marks[task.state] ?? ""} ${task.title} (+${task.points})`}
          </text>
          {task.state === "confirmed" ? null : (
            <text style={stepStyle}>{task.state === "done" ? "Finished, not confirmed yet" : task.step}</text>
          )}
        </node>
      ))}
      {work.hint ? <node style={confirmStyle}><text>{work.hint}</text></node> : null}
      {!doppelganger ? <text style={smallStyle}>Only confirmed tasks count. Be in the BARRACKS at 21:00.</text> : null}
      <text style={smallStyle}>{!doppelganger ? "E: confirm / Tab: lower the arm" : "Tab: lower the arm"}</text>
    </node>
  );
}

// The last half minute, for everybody.
function Countdown({ day, observer }: { day: DayState; observer: boolean }) {
  if (day.truce >= 0) {
    return (
      <node style={topStyle}>
        <node style={alarmStyle}>
          <text style={clockStyle}>{`The hunt begins in ${day.truce} s`}</text>
          <text>The doppelganger cannot strike yet</text>
        </node>
      </node>
    );
  }
  if (day.left < 0) return null;
  return (
    <node style={topStyle}>
      <node style={alarmStyle}>
        <text style={clockStyle}>{`${day.time}  /  ${day.left} s left`}</text>
        {observer ? null : <text>Confirm your work and return to the BARRACKS</text>}
      </node>
    </node>
  );
}

// Stage 9: what everybody has to know at once, whatever they look at.
function Alarm({ day, work }: { day: DayState; work: WorkState | null }) {
  if (day.repair < 0 && !work?.torn) return null;
  return (
    <node style={cornerStyle}>
      {day.repair >= 0 ? <node style={alarmStyle}><text>{`NO ELECTRICITY  ${day.repair}%`}</text></node> : null}
      {work?.torn ? <node style={alarmStyle}><text>SUIT TORN</text></node> : null}
    </node>
  );
}

// Stage 10: how the match ended; the same for everybody.
function End({ day, work }: { day: DayState; work: WorkState | null }) {
  const end = day.ending;
  if (!end) return null;
  // Its own number is on the screen of whoever played it.
  const own = !!work?.number && end.doppelganger.startsWith(work.number);
  return (
    <node style={panelStyle}>
      <text style={{ ...titleStyle, ...(end.won && !own ? goodStyle : badStyle) }}>{end.won && own ? "They got out" : end.title}</text>
      <text>{end.reason}</text>
      <text style={noticeStyle}>{own ? "The doppelganger was you" : `The doppelganger was ${end.doppelganger}`}</text>
      {day.mistaken ? <text style={badStyle}>Today the serum killed an employee</text> : null}
      <text>{`Day ${day.day} of 7`}</text>
    </node>
  );
}

// The end of a day. The team's numbers are the same for everybody; below them are the own ones, if any.
function Results({ day, work, host, week, out }: { day: DayState; work: WorkState | null; host: boolean; week: boolean; out: boolean }) {
  const team = day.result;
  if (!team) return null;
  const own = work?.result;
  const last = day.next < 0;
  // A match may end in the middle of a day: nobody had to be home yet.
  const evening = day.time === "21:00";
  return (
    <node style={day.ending?.won ? asideStyle : appStyle}>
      <node style={cardStyle}>
        <End day={day} work={work} />
        {day.mistaken && !day.ending ? (
          <node style={panelStyle}>
            <text style={badStyle}>The serum killed an employee</text>
            <text style={badStyle}>The doppelganger is still among you</text>
          </node>
        ) : null}
        {day.ending ? null : <text style={titleStyle}>{week && last ? `The week is over / Day ${day.day} of 7` : `Day ${day.day} is over`}</text>}
        {team.quota ? (
          <node style={panelStyle}>
            <text style={team.short ? badStyle : goodStyle}>
              {team.short ? "The team did not meet the quota" : "The team met the quota"}
            </text>
            <text>{`Team points: ${team.points} / ${team.quota}`}</text>
            <text>{`Missing points: ${team.short}`}</text>
          </node>
        ) : null}
        {day.day === 1 ? <text style={team.missed ? badStyle : goodStyle}>{`Compulsory tasks missed: ${team.missed}`}</text> : null}
        {evening ? <text>{`Not in the barracks in time: ${team.late}`}</text> : null}
        <text style={team.fine ? badStyle : goodStyle}>{week ? `Fine today: ${team.fine}, in all: ${team.total} / 100` : `Fine: ${team.fine}`}</text>
        {team.fatal && !day.ending ? <text style={badStyle}>{week ? "The fine reached 100" : "Such a fine would blow the base up"}</text> : null}
        {own ? (
          <node style={panelStyle}>
            <text style={own.met ? goodStyle : work.quota ? badStyle : {}}>
              {work.quota ? `Your points: ${own.points} / ${work.quota}, ${own.met ? "quota met" : "quota not met"}` : "No quota today"}
            </text>
            {out || evening ? (
              <text style={own.in_time && !out ? goodStyle : badStyle}>
                {out ? "You were taken out" : own.in_time ? "You came back in time" : "You were not in the barracks at 21:00"}
              </text>
            ) : null}
            <text>{week ? `Lab funds (LF): +${own.funds}, in all: ${own.total}` : `Lab funds (LF): +${own.funds}`}</text>
            <text style={smallStyle}>Only you see these lines</text>
          </node>
        ) : null}
        {!last ? <text>{`Day ${day.day + 1} begins in ${day.next} s`}</text> : null}
        {host ? (
          <button style={buttonStyle} onClick={() => command("again")}><text>{last ? "Back to lobby" : "Next day now"}</text></button>
        ) : last ? <text>Waiting for the host</text> : null}
        <button style={buttonStyle} onClick={() => command("leave")}><text>Leave</text></button>
      </node>
    </node>
  );
}

// Stage 5: what is under the sight and the three slots.
function Work({ work, day, doppelganger }: { work: WorkState; day: DayState; doppelganger: boolean }) {
  return (
    <node style={coverStyle}>
      <node style={sightStyle}>
        <node style={dotStyle} />
      </node>
      <node style={underSightStyle}>
        {work.hint && !work.screen ? <node style={hintStyle}><text>{work.hint}</text></node> : null}
        {work.progress >= 0 ? (
          <node style={barStyle}>
            <node style={{ ...fillStyle, width: `${work.progress}%` }} />
            {work.mark >= 0 ? <node style={{ ...lineStyle, left: `${work.mark}%` }} /> : null}
          </node>
        ) : null}
        {work.notice ? <node style={hintStyle}><text style={noticeStyle}>{work.notice}</text></node> : null}
      </node>
      {work.screen ? <Screen work={work} day={day} doppelganger={doppelganger} /> : null}
      <node style={slotsStyle}>
        {work.crate_step ? (
          <node style={hintStyle}><text>{`${work.crate_step} / G: put down`}</text></node>
        ) : work.slots.map((name, i) => (
          <node key={i} style={i === work.selected ? selectedSlotStyle : slotStyle}>
            <text style={stepStyle}>{`${i + 1}  ${name || "empty"}`}</text>
          </node>
        ))}
      </node>
    </node>
  );
}

// Stage 7: the menu of gestures while Q is held, and the name of the one just shown.
function Wheel({ wheel }: { wheel: WheelState }) {
  if (!wheel.open) {
    return wheel.shown ? (
      <node style={shownStyle}><node style={hintStyle}><text style={noticeStyle}>{wheel.shown}</text></node></node>
    ) : null;
  }
  const signs = wheel.signs;
  const digits = wheel.labels.length - signs;
  // Both rings start at the top and go clockwise; the pointer is drawn a little further out.
  const place = (i: number) => {
    const [first, count, radius, width] = i < signs ? [0, signs, 230, 160] : [signs, digits, 85, 44];
    const turn = ((i - first) / count) * Math.PI * 2;
    return { left: 320 + radius * Math.sin(turn) - width / 2, top: 280 - radius * Math.cos(turn) - 17, width };
  };
  return (
    <node style={wheelCoverStyle}>
      <node style={wheelStyle}>
        {wheel.labels.map((label, i) => (
          <node key={label} style={{ ...(i === wheel.pick ? pickedStyle : choiceStyle), ...place(i) }}>
            <text style={stepStyle}>{label}</text>
          </node>
        ))}
        <node style={{ ...pointerStyle, left: 320 + wheel.x * 1.4 - 5, top: 280 + wheel.y * 1.4 - 5 }} />
      </node>
    </node>
  );
}

// Volume of this window, in steps of 10; kept until it closes.
function Sound() {
  const [percent, setPercent] = useState(70);
  useEffect(() => {
    const off = on("sound.state", (event) => setPercent(event.percent));
    emit("sound.volume", { change: 0 });
    return off;
  }, []);
  return (
    <node style={soundStyle}>
      <button style={buttonStyle} onClick={() => emit("sound.volume", { change: -1 })}><text>-</text></button>
      <text>{percent ? `Volume: ${percent}%` : "Volume: Off"}</text>
      <button style={buttonStyle} onClick={() => emit("sound.volume", { change: 1 })}><text>+</text></button>
    </node>
  );
}

type LobbyProps = { state: LobbyView; view: string; mouse: string; work: WorkState | null; day: DayState | null; wheel: WheelState | null };

function Lobby({ state, view, mouse, work, day, wheel }: LobbyProps) {
  const host = state.me === state.host;
  const count = state.players.length;
  const canStart = state.ready && count >= state.min && count <= state.max;
  // Stage 3.7: in inspection mode (F3) the lobby steps aside so the viewpoint is visible.
  if (view) {
    return (
      <node style={inspectStyle}>
        <node style={cardStyle}><text>{view}</text></node>
      </node>
    );
  }
  // The lobby may be open again a moment before the day is gone.
  if (state.day && day?.result) return <Results day={day} work={work} host={host} week={state.week} out={state.role === "Observer"} />;
  // Stage 4: while the player controls the view only a short reminder stays on screen.
  if (mouse === "captured") {
    return (
      <node style={coverStyle}>
        {work && day && state.role !== "Observer" ? <Work work={work} day={day} doppelganger={state.role === "Doppelganger"} /> : null}
        {day ? <Countdown day={day} observer={state.role !== "Employee"} /> : null}
        {day ? <Alarm day={day} work={state.role === "Employee" ? work : null} /> : null}
        {day && state.role === "Observer" && day.left < 0 ? (
          <node style={topStyle}>
            <node style={hintStyle}><text>{`Out of the game  /  Day ${day.day}  /  ${day.time}`}</text></node>
          </node>
        ) : null}
        <node style={keysStyle}>
          <text style={stepStyle}>{state.role === "Observer" ? "Observing / WASD, Shift, mouse / Esc: menu" :
            "WASD, Shift: run / E: use / G: put down / 1-3: slot / Tab: tasks / Q: gestures / F: note a number / Esc: menu"}</text>
        </node>
        {wheel && state.role !== "Observer" ? <Wheel wheel={wheel} /> : null}
      </node>
    );
  }
  return (
    <node style={appStyle}>
      <node style={cardStyle}>
        <text style={titleStyle}>{state.day ? `Day ${state.day}${day ? ` / ${day.time}` : ""}` : "Doppely / Lobby"}</text>
        {state.day === 3 && state.week ? <text style={badStyle}>The capsule in CONTAINMENT is broken. One of you is not who they seem.</text> : null}
        {day && day.left >= 0 ? <text style={badStyle}>{`${day.left} s left to return to the BARRACKS`}</text> : null}
        <text>{"Players: " + count + " / " + state.max}</text>
        {state.players.map((id) => (
          <text key={id}>
            {"Player " + id + (id === state.me ? " (you)" : "") + (id === state.host ? " / Host" : "")}
          </text>
        ))}
        {state.day && state.map !== "ready" ? <text>{mapLine(state)}</text> : null}
        {state.day ? (
          <text>{state.role === "Observer" ? "You are out and look on" :
            state.role === "Doppelganger" ? "Your role: Doppelganger" :
            state.role === "Employee" ? "Your role: Employee" : "Waiting for your role..."}</text>
        ) : (
          <node style={panelStyle}>
            <text>{mapLine(state)}</text>
            <text>{state.mode === "Human" ? "Mode: Random human" : "Mode: Model (AI doppelganger)"}</text>
            <text>{state.week ? "Match: a week of seven days" : "Match: one day (day 4)"}</text>
            {host ? (
              <node style={panelStyle}>
                {state.week ? (
                  <button key="one" style={buttonStyle} onClick={() => command("one-day")}><text>Play one day</text></button>
                ) : (
                  <button key="week" style={buttonStyle} onClick={() => command("week")}><text>Play a week</text></button>
                )}
                {state.mode === "Human" ? (
                  <button key="model" style={buttonStyle} onClick={() => command("model")}><text>Select model</text></button>
                ) : (
                  <button key="human" style={buttonStyle} onClick={() => command("human")}><text>Select random human</text></button>
                )}
                {canStart ? (
                  <button style={buttonStyle} onClick={() => command("start")}><text>Start match</text></button>
                ) : <text>{count > state.max ? "Too many players for this mode, at most " + state.max :
                  "Waiting for a ready map and at least " + state.min + " players"}</text>}
              </node>
            ) : <text>Waiting for the host to start</text>}
            {state.notice ? <text>{notices[state.notice] ?? state.notice}</text> : null}
          </node>
        )}
        <Sound />
        {mouse === "free" ? <text>Click outside this panel to continue</text> : null}
        <button style={buttonStyle} onClick={() => command("leave")}><text>Leave</text></button>
      </node>
    </node>
  );
}

export function App() {
  const [address, setAddress] = useState("127.0.0.1");
  const [status, setStatus] = useState("Enter the server IP address");
  const [isConnecting, setIsConnecting] = useState(false);
  const [lobby, setLobby] = useState<LobbyView | null>(null);
  // Stage 3.7: inspection viewpoint (F3), empty otherwise.
  const [view, setView] = useState("");
  // Stage 4: "captured" or "free" mouse during a match, empty otherwise.
  const [mouse, setMouse] = useState("");

  // Stage 5: own tasks, inventory and hints; no tasks for the observer.
  const [work, setWork] = useState<WorkState | null>(null);

  // Stage 6: the clock and what the team has reached.
  const [day, setDay] = useState<DayState | null>(null);

  // Stage 7: the menu of gestures.
  const [wheel, setWheel] = useState<WheelState | null>(null);

  useEffect(() => {
    const offStatus = on("network.status", (event) => {
      setStatus(notices[event.message] ?? event.message);
      setIsConnecting(event.status === "connecting" || event.status === "connected");
      if (event.status === "error") setLobby(null);
    });
    const offLobby = on("lobby.state", (state) => {
      setLobby(state);
      setIsConnecting(false);
    });
    const offView = on("scene.view", (event) => setView(event.label));
    const offPlay = on("play.state", (event) => setMouse(event.mouse));
    const offWork = on("work.state", setWork);
    const offDay = on("day.state", (event) => setDay(event.time ? event : null));
    const offWheel = on("wheel.state", setWheel);
    return () => { offLobby(); offStatus(); offView(); offPlay(); offWork(); offDay(); offWheel(); };
  }, []);

  if (lobby) return <Lobby state={lobby} view={view} mouse={mouse} work={work} day={day} wheel={wheel} />;

  return (
    <node style={appStyle}>
      <text style={titleStyle}>Doppely</text>
      <editableText
        value={address}
        onChange={setAddress}
        maxLength={64}
        autofocus
        ariaLabel="Server IP address"
        style={inputStyle}
      />
      <button
        style={buttonStyle}
        onClick={() => {
          if (isConnecting) return;
          if (!address.trim()) {
            setStatus("Enter the server IP address");
            return;
          }
          setIsConnecting(true);
          emit("network.connect", { address: address.trim() });
        }}
      >
        <text>{isConnecting ? "Connecting..." : "Connect"}</text>
      </button>
      <text>{status}</text>
    </node>
  );
}

const appStyle: BevyStyle = {
  width: "100%",
  height: "100%",
  flexDirection: "column",
  justifyContent: "center",
  alignItems: "center",
  gap: 12,
};

// Beside the open door.
const asideStyle: BevyStyle = { ...appStyle, alignItems: "flexStart", padding: { left: 32 } };

const inspectStyle: BevyStyle = {
  ...appStyle,
  justifyContent: "flexEnd",
  padding: { bottom: 32 },
};

// Stage 3.7: the lobby and day text sit over the 3D scene, so they get a dark backing.
const cardStyle: BevyStyle = {
  flexDirection: "column",
  alignItems: "center",
  gap: 12,
  padding: { horizontal: 24, vertical: 16 },
  backgroundColor: "rgba(10, 11, 13, 0.72)",
};

const hintStyle: BevyStyle = {
  padding: { horizontal: 12, vertical: 6 },
  backgroundColor: "rgba(10, 11, 13, 0.5)",
};

const coverStyle: BevyStyle = {
  positionType: "absolute",
  left: 0,
  top: 0,
  width: "100%",
  height: "100%",
};

const sightStyle: BevyStyle = {
  ...coverStyle,
  justifyContent: "center",
  alignItems: "center",
};

const dotStyle: BevyStyle = {
  width: 4,
  height: 4,
  backgroundColor: "rgba(255, 255, 255, 0.8)",
};

const underSightStyle: BevyStyle = {
  positionType: "absolute",
  left: 0,
  top: "56%",
  width: "100%",
  flexDirection: "column",
  alignItems: "center",
  gap: 8,
};

const barStyle: BevyStyle = {
  width: 220,
  height: 10,
  backgroundColor: "rgba(10, 11, 13, 0.7)",
};

const lineStyle: BevyStyle = {
  positionType: "absolute",
  top: -5,
  width: 4,
  height: 20,
  backgroundColor: "rgb(250, 160, 60)",
};

const cornerStyle: BevyStyle = {
  positionType: "absolute",
  left: 24,
  top: 24,
  flexDirection: "column",
  gap: 8,
};

const fillStyle: BevyStyle = {
  height: "100%",
  backgroundColor: "rgb(80, 210, 110)",
};

const screenStyle: BevyStyle = {
  positionType: "absolute",
  right: 24,
  top: 24,
  width: 470,
  flexDirection: "column",
  gap: 10,
  padding: { horizontal: 18, vertical: 14 },
  border: 2,
  borderColor: "rgba(110, 225, 255, 0.9)",
  backgroundColor: "rgba(8, 44, 58, 0.82)",
};

const rowStyle: BevyStyle = {
  flexDirection: "row",
  justifyContent: "spaceBetween",
  alignItems: "center",
};

const pointsStyle: BevyStyle = { flexDirection: "column", alignItems: "flexEnd", gap: 2 };

const confirmStyle: BevyStyle = {
  padding: { horizontal: 10, vertical: 6 },
  border: 1,
  borderColor: "rgba(110, 225, 255, 0.9)",
};

const topStyle: BevyStyle = {
  positionType: "absolute",
  left: 0,
  top: 24,
  width: "100%",
  justifyContent: "center",
};

const alarmStyle: BevyStyle = {
  flexDirection: "column",
  alignItems: "center",
  gap: 4,
  padding: { horizontal: 20, vertical: 10 },
  backgroundColor: "rgba(120, 20, 16, 0.8)",
};

const taskStyle: BevyStyle = {
  flexDirection: "column",
  gap: 2,
};

const slotsStyle: BevyStyle = {
  positionType: "absolute",
  left: 0,
  bottom: 56,
  width: "100%",
  flexDirection: "row",
  justifyContent: "center",
  gap: 8,
};

const slotStyle: BevyStyle = {
  width: 230,
  padding: { horizontal: 10, vertical: 6 },
  border: 2,
  borderColor: "rgba(255, 255, 255, 0.15)",
  backgroundColor: "rgba(10, 11, 13, 0.6)",
};

const selectedSlotStyle: BevyStyle = {
  ...slotStyle,
  borderColor: "rgb(240, 240, 235)",
};

const shownStyle: BevyStyle = {
  positionType: "absolute",
  left: 0,
  top: "68%",
  width: "100%",
  justifyContent: "center",
};

const wheelCoverStyle: BevyStyle = {
  ...coverStyle,
  justifyContent: "center",
  alignItems: "center",
};

const wheelStyle: BevyStyle = { width: 640, height: 560 };

const choiceStyle: BevyStyle = {
  positionType: "absolute",
  height: 34,
  justifyContent: "center",
  alignItems: "center",
  border: 2,
  borderColor: "rgba(255, 255, 255, 0.15)",
  backgroundColor: "rgba(10, 11, 13, 0.75)",
};

const pickedStyle: BevyStyle = {
  ...choiceStyle,
  borderColor: "rgb(250, 215, 110)",
  backgroundColor: "rgba(90, 70, 20, 0.9)",
};

const pointerStyle: BevyStyle = {
  positionType: "absolute",
  width: 10,
  height: 10,
  backgroundColor: "rgb(240, 240, 235)",
};

const keysStyle: BevyStyle = {
  positionType: "absolute",
  left: 0,
  bottom: 16,
  width: "100%",
  justifyContent: "center",
};

const plainStyle: BevyStyle = { fontSize: 18 };
const activeStyle: BevyStyle = { fontSize: 18, color: "rgb(250, 215, 110)" };
const doneStyle: BevyStyle = { fontSize: 18, color: "rgb(110, 200, 130)" };
const stepStyle: BevyStyle = { fontSize: 16 };
const smallStyle: BevyStyle = { fontSize: 14, color: "rgb(170, 215, 228)" };
const clockStyle: BevyStyle = { fontSize: 28 };
const goodStyle: BevyStyle = { color: "rgb(110, 200, 130)" };
const badStyle: BevyStyle = { color: "rgb(245, 120, 100)" };
const noticeStyle: BevyStyle = { color: "rgb(250, 215, 110)" };

const titleStyle: BevyStyle = {
  fontSize: 32,
};

const inputStyle: BevyStyle = {
  width: 280,
  padding: { horizontal: 8, vertical: 6 },
  border: 1,
};

const soundStyle: BevyStyle = {
  flexDirection: "row",
  alignItems: "center",
  gap: 8,
};

const buttonStyle: BevyStyle = {
  padding: { horizontal: 12, vertical: 8 },
  border: 1,
};

const panelStyle: BevyStyle = {
  flexDirection: "column",
  alignItems: "center",
  gap: 8,
};
