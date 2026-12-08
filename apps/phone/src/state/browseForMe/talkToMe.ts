import { create } from "zustand";
import { browseForMe, type TalkToMeState } from "../../platform/browseForMe";
import { settled } from "../pages/store";

export const useTalkToMe = create<{ state: TalkToMeState | null }>()(() => ({ state: null }));

export const useTalkToMeState = () => useTalkToMe((store) => store.state);

export const talkToMeOffered = () => browseForMe.talkToMe.offered();

export function noteTalkToMeState(state: TalkToMeState) {
  useTalkToMe.setState({ state });
}

export async function refreshTalkToMe() {
  if (!talkToMeOffered()) return;
  const state = await settled(() => browseForMe.talkToMe.state(), null);
  if (state) noteTalkToMeState(state);
}

const changeThen = async (change: () => Promise<void>) => {
  await settled(change, undefined);
  await refreshTalkToMe();
};

export function setTalkToMeOn(on: boolean) {
  const state = useTalkToMe.getState().state;
  if (state) useTalkToMe.setState({ state: { ...state, on } });
  return changeThen(() => browseForMe.talkToMe.setOn(on));
}

export const downloadTalkToMeVoice = () => changeThen(() => browseForMe.talkToMe.download());

export const cancelTalkToMeVoice = () => changeThen(() => browseForMe.talkToMe.cancel());

export const removeTalkToMeVoice = () => changeThen(() => browseForMe.talkToMe.remove());

export function setTalkToMeSpeed(speed: number) {
  const state = useTalkToMe.getState().state;
  if (state) useTalkToMe.setState({ state: { ...state, speed } });
  return changeThen(() => browseForMe.talkToMe.setSpeed(speed));
}

export const talkToMeNotices = () => settled(() => browseForMe.talkToMe.notices(), null);

export const sampleTalkToMeVoice = (name: string) => changeThen(() => browseForMe.talkToMe.sample(name));
