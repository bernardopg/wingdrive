import {createContext, useContext} from 'react';

// Standalone consumers can supply their own messages without depending on i18next.
const defaults = {
	"close": "Close",
	"cancel": "Cancel",
	"closeTab": "Close tab",
	"search": "Search...",
	"clear": "Clear Search",
	"showPassword": "Show Password",
	"hidePassword": "Hide Password",
	"latest": "Jump to latest",
	"decrease": "Decrease",
	"increase": "Increase",
	"value": "Value"
};

export const ControlLabels = createContext(defaults);
export const useControlLabels = () => useContext(ControlLabels);
