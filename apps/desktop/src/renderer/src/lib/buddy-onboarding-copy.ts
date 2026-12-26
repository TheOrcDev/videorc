// The avatar onboarding and library copy (plan 170 D14, plan 239), word for word from
// `docs/buddy-onboarding-copy.md`, the one source the web
// (`lib/buddy-onboarding-copy.ts` on videorc-web) and the app share. Change a
// string in that document first, then here; a test pins the four step titles
// and checks every string below appears in the document verbatim.
//
// `{name}`, `{remaining}`, `{limit}` and `{count}` are filled in by the
// helpers at the bottom. Pure strings: safe for any chunk.

import { DEFAULT_AVATAR_NAME } from '../../../shared/avatar-name'

export const BUDDY_ONBOARDING_STEP_COUNT = 4

/** The four step titles, in order (pinned by tests on both sides). */
export const BUDDY_ONBOARDING_STEP_TITLES = [
  'Meet your avatar',
  'Describe it',
  'Give it a personality',
  'Create your avatar'
] as const

export const BUDDY_ONBOARDING_BUTTONS = {
  back: 'Back',
  next: 'Next',
  /** Step 3 only, when Name is filled. */
  skip: 'Skip for now'
} as const

export const BUDDY_ONBOARDING_STEP1 = {
  lead: 'Create your own Golem, Orc, Goblin, Pirate, Robot, or anything you can describe, and put it in your live stream.',
  demoHeading: 'How it looks on stream',
  /** Appears just before the first bubble. */
  demoChip: 'New follower: Mira',
  /** In order: talk, talk, laugh; the idle pose between them. */
  demoBubbles: [
    'Welcome to the horde, Mira!',
    'We go live every Tuesday at 8, coders_x.',
    'Ha! Good one.'
  ],
  whatItDoesHeading: 'What it does',
  whatItDoes: [
    'Greets followers, subs and raids by name',
    "With Sidekick, answers viewers' questions from what you tell it",
    'Talks in a comic speech bubble, no voice needed',
    'Shows on your stream, in your recordings, or both',
    'Comes alive with Make it Alive'
  ],
  galleryHeading: 'Start from one of ours',
  galleryNote: 'Free for everyone.',
  cardAction: 'Use this one',
  primary: 'Create my own',
  premiumNote: 'Creating your own is part of Videorc Premium.'
} as const

export const BUDDY_ONBOARDING_STEP2 = {
  label: 'What does it look like?',
  placeholder: 'A grumpy stone golem with a mossy back and a lantern',
  examples: ['A tiny dragon in a hoodie', 'A knight made of pizza', 'A wise old owl with glasses'],
  pictureLabel: 'Add a picture for inspiration (optional)',
  pictureHelp:
    'A pet, a logo, a sketch or a selfie. It becomes a new character drawn in the Videorc style. The picture is used once and not kept.',
  pictureChoose: 'Choose a picture',
  pictureRemove: 'Remove',
  pictureTypeError: 'Use a PNG, JPEG or WebP picture.',
  pictureUnreadable: 'That picture could not be read. Try another one.',
  nextHint: 'Describe it or add a picture to continue.'
} as const

export const BUDDY_ONBOARDING_STEP3 = {
  nameLabel: 'Name',
  namePlaceholder: DEFAULT_AVATAR_NAME,
  nameHelp: '1 to 24 characters.',
  personalityLabel: 'Personality',
  personalityPlaceholder: 'Grumpy but kind. Calls viewers pebbles.',
  personalityExamples: ['Cheerful and loud', 'Dry and sarcastic', 'Calm and wise'],
  aboutLabel: 'About you (optional)',
  aboutPlaceholder:
    'I stream indie games on Tuesdays and Fridays at 8 pm. My shop is at example.com/shop.',
  aboutHelp: "Sidekick answers viewers' questions from this."
} as const

export const BUDDY_ONBOARDING_STEP4 = {
  summaryLook: 'Look',
  summaryName: 'Name',
  summaryPersonality: 'Personality',
  summaryAbout: 'About you',
  notSet: 'Not set',
  primary: 'Create my avatar',
  working: 'Drawing the pictures. This takes one to three minutes.',
  poseLabels: { idle: 'Idle', talk: 'Talk', laugh: 'Laugh', think: 'Think' },
  done: 'Saved to your library.',
  use: 'Use as my avatar',
  /** App only, after "Use as my avatar" (plan 172 D12). */
  makeAlive: 'Make it Alive',
  redo: 'Redo',
  poseFailed: 'This pose did not come out. Redo it.'
} as const

/** Step 4 and the library: why creating is not possible now, and its actions. */
export const BUDDY_ONBOARDING_GATES = {
  signedOut: 'Sign in to create an avatar.',
  signIn: 'Sign in',
  free: 'Creating your own avatar is part of Videorc Premium.',
  seePremium: 'View Premium',
  startFromOurs: 'Start from one of ours',
  allowanceUsed: "You've used today's images. You get more tomorrow.",
  failed: "Couldn't draw the pictures. Nothing was used from your allowance. Try again.",
  cloudAiOff: 'Allow cloud AI to create an avatar.'
} as const

export const BUDDY_LIBRARY_COPY = {
  title: 'My avatars',
  official: 'Official',
  mine: 'Made by you',
  active: 'Active',
  use: 'Use',
  rename: 'Rename',
  editPersonality: 'Edit personality',
  delete: 'Delete',
  makeAlive: 'Make it Alive',
  /** Opens the onboarding, which asks for more: an ellipsis (docs/ui-copy.md). */
  newBuddy: 'New avatar…',
  emptyMine: 'Avatars you create show up here and in your Videorc account.',
  deleteBody: 'Its pictures are removed from your Videorc account.',
  cancel: 'Cancel',
  signedOut: 'Sign in to see the avatars you made on videorc.com.',
  invitation: 'Make this avatar your own, or pick another.',
  invitationAction: 'Start',
  /** Plan 172 D12: the tag on a card whose avatar moves. */
  alive: 'Alive',
  /** Plan 172 D10: an avatar made only on this computer joins the library. */
  saveToLibrary: 'Save to my library'
} as const

// --- Filled-in strings --------------------------------------------------------

/** "Step 2 of 4". */
export function buddyOnboardingProgress(step: number): string {
  return `Step ${step} of ${BUDDY_ONBOARDING_STEP_COUNT}`
}

/** "Uses 4 of your 20 images left today." */
export function buddyOnboardingAllowance(remaining: number): string {
  return `Uses 4 of your ${remaining} images left today.`
}

/** "Your library is full (30 avatars). Delete one to make room." */
export function buddyLibraryFullLine(limit: number): string {
  return `Your library is full (${limit} avatars). Delete one to make room.`
}

/** "Delete Grum?" */
export function buddyLibraryDeleteTitle(name: string): string {
  return `Delete ${name}?`
}

/** "Grum was picked in your Videorc account." */
export function buddyLibraryPickedElsewhere(name: string): string {
  return `${name} was picked in your Videorc account.`
}

/** "Mossback is only on this computer." (plan 172 D10) */
export function buddyLibraryLocalOnly(name: string): string {
  return `${name} is only on this computer.`
}

/** "Downloading Golmar's moves." (plan 172 D4, D10) */
export function buddyLibraryAliveDownloading(name: string): string {
  return `Downloading ${name}'s moves.`
}

/** "Saving Grum's moves to your library." (plan 172 D10) */
export function buddyLibraryAliveUploading(name: string): string {
  return `Saving ${name}'s moves to your library.`
}

/** "Saving Mossback to your library." (plan 172 D10) */
export function buddyLibraryImporting(name: string): string {
  return `Saving ${name} to your library.`
}

/** "12/600": a field's counter. */
export function buddyOnboardingCounter(count: number, max: number): string {
  return `${count}/${max}`
}
