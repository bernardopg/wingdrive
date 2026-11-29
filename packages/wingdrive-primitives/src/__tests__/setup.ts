import {GlobalRegistrator} from '@happy-dom/global-registrator';

// Registered once per process and never unregistered: React's scheduler keeps
// using the window's timers after a test file ends.
if (!GlobalRegistrator.isRegistered) GlobalRegistrator.register();

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

// Framer Motion animations finish instantly; happy-dom cancels the Web
// Animations it starts with an AbortError that would fail the next test.
const {MotionGlobalConfig} = await import('framer-motion');
MotionGlobalConfig.skipAnimations = true;

// Testing Library binds `screen` to document.body when it loads, so it is
// imported here, after the DOM exists, and test files import it from this module.
export const {act, cleanup, fireEvent, render, renderHook, screen, waitFor, within} = await import(
	'@testing-library/react'
);
